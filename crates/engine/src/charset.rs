//! Subtitle files written before UTF-8 was the rule: in Windows-1251, Shift JIS, GBK and the
//! rest of the character sets a system once had by its language.
//!
//! Such a file does not say which set it is in, and FFmpeg refuses every line of it that is not
//! UTF-8: the track is in the menu and nothing is ever shown. So the set is guessed here from
//! the letters themselves, the way a browser guesses it for an old page, and the text is handed
//! on as UTF-8. It is done here and not by FFmpeg's own conversion because that needs iconv,
//! which its build for Android does not have, and has to be told the set in any case.

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

/// The largest file read whole to be looked at. A film's subtitles are under a megabyte, the
/// most elaborate of styled ones a few tens; anything larger is left to FFmpeg as it lies.
pub(crate) const LARGEST: u64 = 64 * 1024 * 1024;

/// How much of the text the set is guessed from: a film's worth of lines. The file is read
/// again at every seek, and guessing from ten megabytes of styled signs took a third of a
/// second.
const ENOUGH: usize = 128 * 1024;

/// What a subtitle file says, in UTF-8, and the name of the character set it was in, unless it
/// was UTF-8 already. UTF-16 is known by the mark it begins with, and is not left to FFmpeg
/// either, which loses part of the first letter of a line in it when that is not an ASCII one
/// (`ff_text_peek_r8` keeps one byte of it).
pub(crate) fn to_utf8(bytes: Vec<u8>) -> (String, Option<&'static str>) {
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return (text, None),
        Err(e) => e.into_bytes(),
    };
    let charset = match Encoding::for_bom(&bytes) {
        Some((charset, _)) => charset,
        None if mostly_utf8(&bytes) => encoding_rs::UTF_8,
        None => guess(&bytes),
    };
    // Where something is broken in the text, the letters that are broken are lost, not the
    // lines they stand in.
    let (text, _) = charset.decode_with_bom_removal(&bytes);
    (text.into_owned(), Some(charset.name()))
}

/// The character set older than UTF-8 that the letters show the text to be in.
fn guess(bytes: &[u8]) -> &'static Encoding {
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    let mut left = ENOUGH;
    // Only the lines that have such letters in them say anything, and only from the word the
    // first of them is in: before it there may be a drawing longer than all that is heeded.
    // No set has the byte that ends a line inside a letter.
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        let Some(letter) = line.iter().position(|b| !b.is_ascii()) else {
            continue;
        };
        let word = line[..letter]
            .iter()
            .rposition(|b| !b.is_ascii_alphabetic());
        let line = &line[word.unwrap_or(0)..];
        // A line may be the whole of a file, as where lines end in the old way of the Mac.
        detector.feed(&line[..line.len().min(left)], false);
        left = left.saturating_sub(line.len());
        if left == 0 {
            break;
        }
    }
    // The end of the text is said only where it was come to: a letter cut in half there would
    // rule out the very set it is in.
    if left > 0 {
        detector.feed(b"", true);
    }
    let charset = detector.guess(None, Utf8Detection::Deny);
    if LATIN.contains(&charset) && words_beyond_ascii(bytes) {
        return encoding_rs::WINDOWS_1251;
    }
    charset
}

/// The sets of languages written in Latin letters, most of which are ASCII.
static LATIN: [&Encoding; 7] = [
    encoding_rs::WINDOWS_1250,
    encoding_rs::WINDOWS_1252,
    encoding_rs::WINDOWS_1254,
    encoding_rs::WINDOWS_1257,
    encoding_rs::WINDOWS_1258,
    encoding_rs::ISO_8859_2,
    encoding_rs::ISO_8859_4,
];

/// Whether the letters beyond ASCII make up whole words, with no ASCII letter beside any. No
/// language of those sets is written so, Russian is: a file of a few short words ("Да.",
/// "Нет.") says too little for the guess, and was taken for French.
fn words_beyond_ascii(bytes: &[u8]) -> bool {
    // The Russian alphabet in Windows-1251.
    let high = |b: u8| b >= 0xC0 || b == 0xA8 || b == 0xB8;
    let mut together = false;
    for (n, pair) in bytes.windows(2).enumerate() {
        if high(pair[0]) && high(pair[1]) {
            together = true;
        } else if (high(pair[0]) && pair[1].is_ascii_alphabetic())
            // The letter of a line break written `\N` belongs to no word.
            || (high(pair[1]) && pair[0].is_ascii_alphabetic() && (n == 0 || bytes[n - 1] != b'\\'))
        {
            return false;
        }
    }
    together
}

/// Whether text that is not UTF-8 throughout is UTF-8 all the same, with a few bytes damaged.
///
/// In any other set letters fall together into something that reads as UTF-8 only here and
/// there. But a short file may say the same word over and over, and in GBK 谢谢 reads as two
/// letters of UTF-8: as many whole letters as broken ones prove nothing. What is counted is
/// the bytes that stand where UTF-8 wants them after the first of a letter, and there must be
/// three for every place that is broken.
///
/// A language written in ASCII letters has few others to count. There one whole letter for
/// one broken will do, if it stands in a word of ASCII ones ("Café"), as the letters of
/// another set that happen to read as UTF-8 seldom do.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut letters, mut in_words, mut following, mut broken) = (0usize, 0usize, 0usize, 0usize);
    for chunk in bytes.utf8_chunks() {
        let text = chunk.valid().as_bytes();
        for (at, letter) in chunk.valid().char_indices().filter(|(_, c)| !c.is_ascii()) {
            letters += 1;
            following += letter.len_utf8() - 1;
            let after = text.get(at + letter.len_utf8());
            in_words += usize::from(
                ends_in_ascii_letter(&text[..at]) || after.is_some_and(u8::is_ascii_alphabetic),
            );
        }
        broken += usize::from(!chunk.invalid().is_empty());
    }
    following >= 3 * broken || (letters >= broken && 2 * in_words >= letters)
}

/// Whether the last byte is a letter of a word in ASCII. That of a line break written `\N`
/// belongs to no word.
fn ends_in_ascii_letter(text: &[u8]) -> bool {
    match text {
        [.., b'\\', _] => false,
        [.., last] => last.is_ascii_alphabetic(),
        [] => false,
    }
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
            let (text, found) = to_utf8(file(lines, charset));
            for line in *lines {
                assert!(text.contains(line), "{charset} taken for {found:?}: {text}");
            }
        }
    }

    /// A file of signs or of a few words has too few letters to guess from.
    #[test]
    fn a_few_short_words_in_russian_are_not_french() {
        for lines in [
            &["Да.", "Нет.", "Что?"][..],
            &["OK", "Да\\NЯ"],
            &["Hello, John.", "Стой!"],
        ] {
            let (text, found) = to_utf8(file(lines, "windows-1251"));
            for line in lines {
                assert!(text.contains(line), "taken for {found:?}: {text}");
            }
        }
        let (text, _) = to_utf8(file(&["Où ?", "Là-bas."], "windows-1252"));
        assert!(text.contains("Là-bas."), "{text}");
    }

    /// 谢谢 is the letters "лл" of UTF-8 to the byte, and most of the other words here have
    /// one such letter in them: nine whole for eight broken.
    #[test]
    fn a_short_file_in_gbk_is_not_damaged_utf8() {
        let lines = ["谢谢你", "没关系", "什么？", "为什么？"];
        let (text, found) = to_utf8(file(&lines, "gbk"));
        for line in lines {
            assert!(text.contains(line), "taken for {found:?}: {text}");
        }
    }

    /// The set is guessed from the beginning of a long text, wherever its lines end, if they
    /// do at all. What is not heeded is Russian: with it, the guess would be another.
    #[test]
    fn only_the_beginning_of_a_long_text_is_heeded() {
        let japanese = encoding_rs::SHIFT_JIS
            .encode("久しぶりだね、元気だった？ ")
            .0;
        let russian = encoding_rs::WINDOWS_1251
            .encode("Мы не виделись целую вечность. ")
            .0;
        for end in ["\n", "\r", ""] {
            // As many as are heeded, and one that is cut in the middle: the cut falls on
            // either half of a letter.
            for before in ["", "a"] {
                let mut bytes = before.as_bytes().to_vec();
                while bytes.len() < ENOUGH + 100 {
                    bytes.extend_from_slice(&japanese);
                    bytes.extend_from_slice(end.as_bytes());
                }
                for _ in 0..20_000 {
                    bytes.extend_from_slice(&russian);
                    bytes.extend_from_slice(end.as_bytes());
                }
                assert_eq!(guess(&bytes).name(), "Shift_JIS", "lines ending in {end:?}");
            }
        }
    }

    /// A drawing longer than all that is heeded does not hide the words after it.
    #[test]
    fn words_after_a_long_drawing_are_heeded() {
        let mut bytes = b"m 0 0 l 100 100 ".repeat(ENOUGH / 8);
        bytes.extend(
            file(RUSSIAN, "windows-1251")
                .into_iter()
                .filter(|b| !b"\r\n".contains(b)),
        );
        assert_eq!(guess(&bytes).name(), "windows-1251");
    }

    /// What says that it is Unicode is not guessed at.
    #[test]
    fn unicode_is_taken_at_its_word() {
        for text in [
            "",
            "1\n00:00:01,000 --> 00:00:02,000\nPlain\n",
            "Привет",
            "\u{FEFF}Привет",
        ] {
            assert_eq!(to_utf8(text.into()), (text.into(), None));
        }
        for (bytes, charset) in [
            (b"\xFF\xFE\x1F\x04\x40\x04", "UTF-16LE"),
            (b"\xFE\xFF\x04\x1F\x04\x40", "UTF-16BE"),
        ] {
            assert_eq!(to_utf8(bytes.to_vec()), ("Пр".into(), Some(charset)));
        }
    }

    /// One bad byte in a UTF-8 file is one letter lost, not the whole file read as something
    /// else.
    #[test]
    fn a_damaged_utf8_file_stays_utf8() {
        for mark in ["", "\u{FEFF}"] {
            let mut bytes = format!("{mark}{}", RUSSIAN.join("\n")).into_bytes();
            bytes.extend_from_slice(b"\n\xD0\n");
            let (text, charset) = to_utf8(bytes);
            assert_eq!(charset, Some("UTF-8"));
            assert!(RUSSIAN.iter().all(|line| text.contains(line)), "{text}");
        }
        // The same where letters outside ASCII are rare.
        let (text, _) = to_utf8(b"Caf\xC3\xA9\nNa\xC3ve\n".to_vec());
        assert!(text.contains("Café"), "{text}");
    }
}
