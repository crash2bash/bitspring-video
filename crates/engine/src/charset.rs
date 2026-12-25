//! Subtitle files written before UTF-8 was the rule: in Windows-1251, Shift JIS, GBK and the
//! rest of the character sets a system once had by its language.
//!
//! Such a file does not say which set it is in, and FFmpeg refuses every line of it that is not
//! UTF-8: the track is in the menu and nothing is ever shown. So the set is guessed here from
//! the letters themselves, the way a browser guesses it for an old page, and the text is handed
//! on as UTF-8. It is done here and not by FFmpeg's own conversion because that needs iconv,
//! which its build for Android does not have, and has to be told the set in any case.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};

/// The largest file read whole to be looked at. A film's subtitles are under a megabyte, the
/// most elaborate of styled ones a few tens; anything larger is left to FFmpeg as it lies.
pub(crate) const LARGEST: u64 = 64 * 1024 * 1024;

/// How much of the text the set is guessed from: a film's worth of lines. The file is read
/// again at every seek, and guessing from ten megabytes of styled signs took a third of a
/// second.
const ENOUGH: usize = 128 * 1024;

/// What a subtitle file says, in UTF-8, and the name of the character set it was in. `None`
/// when it can be read as it lies: it is UTF-8 already, or begins with a mark saying which
/// Unicode it is in, which FFmpeg goes by itself.
pub(crate) fn to_utf8(bytes: &[u8]) -> Option<(String, &'static str)> {
    let marked = [&b"\xEF\xBB\xBF"[..], b"\xFF\xFE", b"\xFE\xFF"]
        .iter()
        .any(|mark| bytes.starts_with(mark));
    if (marked && !bytes.starts_with(b"\xEF\xBB\xBF")) || std::str::from_utf8(bytes).is_ok() {
        return None;
    }
    if marked || mostly_utf8(bytes) {
        // UTF-8 with something broken in it: the letters that are broken are lost, not the
        // lines they stand in.
        return Some((String::from_utf8_lossy(bytes).into_owned(), "UTF-8"));
    }
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    let mut fed = 0;
    // Only the lines that have such letters in them say anything. No set has the byte that ends
    // a line inside a letter.
    for line in bytes
        .split_inclusive(|&b| b == b'\n')
        .filter(|line| !line.is_ascii())
    {
        detector.feed(line, false);
        fed += line.len();
        if fed >= ENOUGH {
            break;
        }
    }
    detector.feed(b"", true);
    let charset = detector.guess(None, Utf8Detection::Deny);
    let (text, _) = charset.decode_without_bom_handling(bytes);
    Some((text.into_owned(), charset.name()))
}

/// Whether text that is not UTF-8 throughout is UTF-8 all the same, with a few bytes damaged.
/// In any other set letters fall together into something that reads as UTF-8 only here and
/// there: at most once for every four that do not, in lines of a dozen languages. So a file
/// in which as many letters are whole as broken is UTF-8, few as they may be in a language
/// that seldom leaves ASCII.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut whole, mut broken) = (0usize, 0usize);
    for chunk in bytes.utf8_chunks() {
        whole += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        broken += usize::from(!chunk.invalid().is_empty());
    }
    whole >= broken
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few lines as a subtitle file has them, in the set named.
    fn file(lines: &[&str], charset: &str) -> Vec<u8> {
        let text: String = lines
            .iter()
            .enumerate()
            .map(|(n, line)| {
                format!(
                    "{}\r\n00:00:0{n},000 --> 00:00:0{n},900\r\n<i>{line}</i>\r\n\r\n",
                    n + 1
                )
            })
            .collect();
        let set = encoding_rs::Encoding::for_label(charset.as_bytes()).unwrap();
        let (bytes, _, lost) = set.encode(&text);
        assert!(!lost, "{charset} has no way to write these lines");
        bytes.into_owned()
    }

    const RUSSIAN: &[&str] = &[
        "Привет! Как у тебя дела?",
        "Мы не виделись уже целую вечность.",
        "Ёлка, съезд, объявление: «да».",
    ];

    /// What is read back is what was written, whichever set a language's files used to be in.
    #[test]
    fn a_file_in_an_old_character_set_is_read() {
        let samples: &[(&str, &[&str])] = &[
            ("windows-1251", RUSSIAN),
            (
                "koi8-r",
                &["Привет! Как у тебя дела?", "Мы не виделись целую вечность."],
            ),
            (
                "ibm866",
                &["Привет! Как у тебя дела?", "Мы не виделись целую вечность."],
            ),
            (
                "windows-1251",
                &[
                    "Привіт! Як твої справи?",
                    "Ми не бачилися цілу вічність, їй-богу.",
                ],
            ),
            (
                "windows-1252",
                &[
                    "Où étais-tu passé ? Ça fait une éternité.",
                    "Je t’ai cherché, mon frère.",
                ],
            ),
            (
                "windows-1252",
                &[
                    "Schön, dich zu sehen.",
                    "Wir müssen los, die Straße ist gesperrt.",
                ],
            ),
            (
                "windows-1250",
                &[
                    "Cześć! Dawno się nie widzieliśmy.",
                    "Proszę, pomóż mi. Źle się czuję.",
                ],
            ),
            (
                "windows-1254",
                &[
                    "Günaydın, nasılsın bugün?",
                    "Şimdi gitmeliyiz, başka çaremiz yok.",
                ],
            ),
            (
                "windows-1253",
                &["Γεια σου! Τι κάνεις;", "Έχουμε να βρεθούμε πολύ καιρό."],
            ),
            (
                "windows-1256",
                &["مرحبا، كيف حالك اليوم؟", "لم نلتق منذ وقت طويل."],
            ),
            (
                "shift_jis",
                &["久しぶりだね、元気だった？", "ずっと君を探していたんだ。"],
            ),
            (
                "euc-kr",
                &["안녕하세요, 오랜만이에요.", "계속 당신을 찾고 있었어요."],
            ),
            ("gbk", &["你好，好久不见了。", "我一直在找你，你去哪儿了？"]),
            (
                "big5",
                &["你好，好久不見了。", "我一直在找你，你去哪兒了？"],
            ),
        ];
        for (charset, lines) in samples {
            let (text, found) = to_utf8(&file(lines, charset)).unwrap();
            for line in *lines {
                assert!(text.contains(line), "{charset} taken for {found}: {text}");
            }
        }
    }

    /// What FFmpeg reads by itself is left to it.
    #[test]
    fn unicode_is_left_as_it_lies() {
        assert!(to_utf8(b"1\n00:00:01,000 --> 00:00:02,000\nPlain\n").is_none());
        assert!(to_utf8("Привет".as_bytes()).is_none());
        assert!(to_utf8("\u{FEFF}Привет".as_bytes()).is_none());
        assert!(to_utf8(b"\xFF\xFE\x1F\x04\x40\x04").is_none());
        assert!(to_utf8(b"\xFE\xFF\x04\x1F\x04\x40").is_none());
        assert!(to_utf8(b"").is_none());
    }

    /// One bad byte in a UTF-8 file is one letter lost, not the whole file read as something
    /// else.
    #[test]
    fn a_damaged_utf8_file_stays_utf8() {
        for mark in ["", "\u{FEFF}"] {
            let mut bytes = format!("{mark}{}", RUSSIAN.join("\n")).into_bytes();
            bytes.extend_from_slice(b"\n\xD0\n");
            let (text, charset) = to_utf8(&bytes).unwrap();
            assert_eq!(charset, "UTF-8");
            assert!(RUSSIAN.iter().all(|line| text.contains(line)), "{text}");
        }
        // The same where letters outside ASCII are rare.
        let (text, _) = to_utf8(b"Caf\xC3\xA9\nNa\xC3ve\n").unwrap();
        assert!(text.contains("Café"), "{text}");
    }
}
