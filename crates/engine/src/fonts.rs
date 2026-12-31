//! Which fonts subtitles are drawn with where libass has nobody to ask: on Android.
//!
//! The choosing itself is in `c/bsv_android_fonts.inc`. Here is what it goes by: the language
//! a track is in, and on Android 9 the system's own list of its fonts. Later systems are asked
//! for the font of a letter outright, and say of the list that programs should not read it.

use std::ffi::CStr;

/// The language in whose shapes to draw the letters that Chinese, Japanese and Korean share,
/// from what a file says of its track. Empty when the track is in none of the three, or does
/// not say.
pub(crate) fn letters(language: &str, title: &str) -> &'static CStr {
    let (language, title) = (language.to_lowercase(), title.to_lowercase());
    let said = |text: &str, names: &[&str]| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|word| names.contains(&word))
    };
    let traditional = |text: &str| {
        text.contains('繁')
            || said(
                text,
                &[
                    "hant",
                    "cht",
                    "tc",
                    "tw",
                    "hk",
                    "mo",
                    "yue",
                    "traditional",
                    "trad",
                ],
            )
    };
    let simplified = |text: &str| {
        text.contains('简') || said(text, &["hans", "chs", "sc", "cn", "sg", "simplified"])
    };
    match language.split(['-', '_']).next().unwrap_or("") {
        "ja" | "jpn" => c"ja",
        "ko" | "kor" => c"ko",
        // Files have one code for Chinese however it is written: the title is gone by where
        // the code does not say.
        "zh" | "zho" | "chi" | "cmn" | "chs" | "cht" | "yue" => {
            // "zh-Hans-HK": the script, where it is named, goes before the place.
            let hans = said(&language, &["hans"])
                || (!traditional(&language) && (simplified(&language) || !traditional(&title)));
            if hans { c"zh-Hans" } else { c"zh-Hant" }
        }
        "" | "und" => {
            if said(&title, &["ja", "jpn", "jp", "japanese", "日本語"]) {
                c"ja"
            } else if said(&title, &["ko", "kor", "korean", "한국어"]) {
                c"ko"
            } else if traditional(&title) {
                c"zh-Hant"
            } else if simplified(&title) || said(&title, &["zh", "zho", "chi", "chinese"]) {
                c"zh-Hans"
            } else {
                c""
            }
        }
        _ => c"",
    }
}

/// A font of the system's list: its file's name, its place in the file, and the languages it
/// is for, each between commas.
#[cfg(any(test, target_os = "android"))]
#[derive(Debug, PartialEq)]
struct Listed {
    file: String,
    index: i32,
    languages: String,
}

/// The fonts Android falls back to, in its order, out of `/system/etc/fonts.xml`: of each
/// family that has no name, the upright font nearest to the usual weight. Emoji are left out:
/// they are coloured pictures, which libass does not draw.
#[cfg(any(test, target_os = "android"))]
fn listed(xml: &str) -> Vec<Listed> {
    let mut rest = String::with_capacity(xml.len());
    let mut parts = xml.split("<!--");
    rest.push_str(parts.next().unwrap_or(""));
    for part in parts {
        rest.push_str(part.split_once("-->").map_or("", |(_, after)| after));
    }
    // `<family lang="ja">` and `<font weight="400" index="0">file.ttc`: a tag is its name and
    // the attributes after it, up to the bracket.
    let attribute = |tag: &str, name: &str| -> Option<String> {
        let (_, after) = tag.split_once(&format!(" {name}=\""))?;
        Some(after.split_once('"')?.0.to_string())
    };
    let mut found = Vec::new();
    for family in rest.split("<family").skip(1) {
        let family = family.split("</family>").next().unwrap_or("");
        // The whole list is a `<familyset>`.
        let Some((tag, inside)) = family
            .split_once('>')
            .filter(|_| !family.starts_with("set"))
        else {
            continue;
        };
        let languages: String = attribute(tag, "lang")
            .unwrap_or_default()
            .split([',', ' '])
            .filter(|l| !l.is_empty())
            .map(|l| format!("{l},"))
            .collect();
        if attribute(tag, "name").is_some() || languages.contains("Zsye") {
            continue;
        }
        let nearest = inside
            .split("<font")
            .skip(1)
            .filter_map(|font| {
                let (tag, text) = font.split_once('>')?;
                let file = text.split('<').next()?.trim();
                let upright = attribute(tag, "style").is_none_or(|s| s == "normal");
                let weight: i32 = attribute(tag, "weight").map_or(Some(400), |w| w.parse().ok())?;
                (upright && attribute(tag, "fallbackFor").is_none() && !file.is_empty()).then(
                    || {
                        let index = attribute(tag, "index").and_then(|i| i.parse().ok());
                        ((weight - 400).abs(), file, index.unwrap_or(0))
                    },
                )
            })
            .min_by_key(|(away, ..)| *away);
        if let Some((_, file, index)) = nearest {
            found.push(Listed {
                file: file.to_string(),
                index,
                languages: format!(",{languages}"),
            });
        }
    }
    found
}

/// Give the C side the system's list, if it has to go by it. Does its work once.
#[cfg(target_os = "android")]
pub(crate) fn hand_over() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: looks functions of the system up, here alone and before any gpu is made.
        if unsafe { crate::ffi::bsv_android_wants_fonts() } == 0 {
            return;
        }
        let fonts = match std::fs::read_to_string("/system/etc/fonts.xml") {
            Ok(xml) => listed(&xml),
            Err(e) => {
                eprintln!(
                    "[warn] subtitles have Roboto alone, the system's fonts not being listed: {e}"
                );
                return;
            }
        };
        for font in &fonts {
            let path = std::ffi::CString::new(format!("/system/fonts/{}", font.file));
            let languages = std::ffi::CString::new(font.languages.as_str());
            if let (Ok(path), Ok(languages)) = (path, languages) {
                // SAFETY: both strings outlive the call, which copies them.
                unsafe {
                    crate::ffi::bsv_android_add_font(path.as_ptr(), font.index, languages.as_ptr())
                };
            }
        }
        eprintln!(
            "[info] subtitles: {} fonts in the system's list",
            fonts.len()
        );
    });
}

#[cfg(test)]
mod tests {
    use super::{Listed, letters, listed};

    #[test]
    fn shared_letters_take_the_shapes_of_the_tracks_language() {
        for (language, title, expected) in [
            ("jpn", "", c"ja"),
            ("ja", "Signs", c"ja"),
            ("kor", "", c"ko"),
            ("chi", "", c"zh-Hans"),
            ("zho", "Simplified", c"zh-Hans"),
            ("chi", "Chinese (Traditional)", c"zh-Hant"),
            ("chi", "繁體中文", c"zh-Hant"),
            ("zh-TW", "", c"zh-Hant"),
            ("zh_Hans", "", c"zh-Hans"),
            ("zh-Hans-HK", "", c"zh-Hans"),
            ("yue-Hans", "", c"zh-Hans"),
            ("yue", "", c"zh-Hant"),
            // What files beside a film are named: `film.cht.srt`, `film.zh-Hant.srt`.
            ("cht", "cht", c"zh-Hant"),
            ("", "zh-Hant", c"zh-Hant"),
            ("", "Japanese", c"ja"),
            ("und", "", c""),
            ("", "", c""),
            // A title does not overrule what the code says.
            ("eng", "Japanese audio, English signs", c""),
            ("chi", "For the Japanese dub", c"zh-Hans"),
            ("zh-Hant", "Japanese audio, Chinese subtitles", c"zh-Hant"),
            ("zh-Hans", "Not the traditional one", c"zh-Hans"),
            ("rus", "", c""),
        ] {
            assert_eq!(letters(language, title), expected, "{language:?} {title:?}");
        }
    }

    /// Out of Android 9's own list, with its comments, its families by name, bold fonts, fonts
    /// for text with serifs and fonts squeezed to the height of Latin.
    const ANDROID_9: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- <family lang="und-Xxxx"><font weight="400" style="normal">Not.ttf</font></family> -->
<familyset version="23">
    <family name="sans-serif">
        <font weight="400" style="normal">Roboto-Regular.ttf</font>
        <font weight="400" style="italic">Roboto-Italic.ttf</font>
    </family>
    <alias name="arial" to="sans-serif" />
    <!-- fallback fonts -->
    <family lang="und-Arab" variant="elegant">
        <font weight="700" style="normal">NotoNaskhArabic-Bold.ttf</font>
        <font weight="400" style="normal">NotoNaskhArabic-Regular.ttf</font>
    </family>
    <family lang="und-Arab" variant="compact">
        <font weight="400" style="normal">NotoNaskhArabicUI-Regular.ttf</font>
    </family>
    <family lang="zh-Hant zh-Bopo">
        <font weight="400" style="normal" index="3">NotoSansCJK-Regular.ttc</font>
        <font weight="400" style="normal" index="3" fallbackFor="serif">NotoSerifCJK-Regular.ttc</font>
    </family>
    <family lang="und-Zsye">
        <font weight="400" style="normal">NotoColorEmoji.ttf</font>
    </family>
    <family>
        <font weight="400" style="normal">
            Maker.ttf
            <axis tag="wght" stylevalue="400"/>
        </font>
    </family>
</familyset>"#;

    #[test]
    fn the_systems_list_is_read_in_its_order() {
        let font = |file: &str, index, languages: &str| Listed {
            file: file.into(),
            index,
            languages: languages.into(),
        };
        assert_eq!(
            listed(ANDROID_9),
            [
                font("NotoNaskhArabic-Regular.ttf", 0, ",und-Arab,"),
                font("NotoNaskhArabicUI-Regular.ttf", 0, ",und-Arab,"),
                font("NotoSansCJK-Regular.ttc", 3, ",zh-Hant,zh-Bopo,"),
                font("Maker.ttf", 0, ","),
            ]
        );
    }

    #[test]
    fn a_broken_list_gives_what_can_be_read() {
        assert_eq!(listed(""), []);
        assert_eq!(listed("<family lang=\"ja\"><font weight=\"4"), []);
        assert_eq!(listed("<!-- never closed <family><font>a.ttf"), []);
    }
}
