//! What languages are called: by people, by tesseract and by the rest of the world.

/// A language text can be read in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Language {
    /// What the engine calls it, such as `spa` or `es-ES`.
    pub code: String,
    pub name: String,
}

impl Language {
    pub fn of(code: impl Into<String>) -> Self {
        let code = code.into();
        let name = match known(&code) {
            Some(known) if known.is_exactly(&code) => known.name.into(),
            Some(known) => format!("{} ({code})", known.name),
            None => code.clone(),
        };
        Self { code, name }
    }
}

/// The codes in what someone wrote, be it `eng+spa` or `en, es`.
pub fn codes(written: &str) -> impl Iterator<Item = &str> {
    written
        .split(|c: char| matches!(c, '+' | ',') || c.is_whitespace())
        .filter(|code| !code.is_empty() && !code.eq_ignore_ascii_case("auto"))
}

/// The one of `installed` that `code` stands for, however it is written.
pub fn find<'a>(code: &str, installed: &'a [Language]) -> Option<&'a Language> {
    let exact = installed
        .iter()
        .find(|language| language.code.eq_ignore_ascii_case(code));
    exact.or_else(|| {
        let wanted = known(code)?;
        installed
            .iter()
            .filter(|language| known(&language.code) == Some(wanted))
            // `spa` and not `spa_old`.
            .min_by_key(|language| language.code.len())
    })
}

/// What text is read in when nobody wrote a language: in English, or in what there is.
pub fn by_default(installed: &[Language]) -> &[Language] {
    // Each one takes its time.
    const MOST: usize = 3;
    match find("eng", installed) {
        Some(english) => std::slice::from_ref(english),
        None => &installed[..installed.len().min(MOST)],
    }
}

/// Whether `written` has `language`, which is one of `installed` or is not there.
pub fn is_written(language: &Language, written: &str, installed: &[Language]) -> bool {
    codes(written).any(|code| means(code, language, installed))
}

/// `written` without `language`, or with it when it was not there. Windows reads one at a time.
pub fn with_or_without(written: &str, language: &Language, installed: &[Language]) -> String {
    let others = codes(written).filter(|code| !means(code, language, installed));
    let mut chosen: Vec<&str> = others.collect();
    if !is_written(language, written, installed) {
        if cfg!(target_os = "windows") {
            chosen.clear();
        }
        chosen.push(&language.code);
    }
    chosen.join("+")
}

/// What is in `written` and not in `installed`.
pub fn missing(written: &str, installed: &[Language]) -> Vec<Language> {
    let missing = codes(written).filter(|code| find(code, installed).is_none());
    missing.map(Language::of).collect()
}

fn means(code: &str, language: &Language, installed: &[Language]) -> bool {
    code.eq_ignore_ascii_case(&language.code) || find(code, installed) == Some(language)
}

#[derive(Debug, PartialEq, Eq)]
struct Known {
    tag: &'static str,
    tesseract: &'static str,
    name: &'static str,
}

impl Known {
    fn is_exactly(&self, code: &str) -> bool {
        [self.tag, self.tesseract]
            .iter()
            .any(|own| own.eq_ignore_ascii_case(code))
    }
}

/// The language of `code`, or of what is left of it without its last parts: `es-MX` is Spanish.
fn known(mut code: &str) -> Option<&'static Known> {
    loop {
        let found = KNOWN.iter().find(|known| known.is_exactly(code));
        if found.is_some() {
            return found;
        }
        code = code.rsplit_once(['-', '_'])?.0;
    }
}

const fn known_as(tag: &'static str, tesseract: &'static str, name: &'static str) -> Known {
    Known {
        tag,
        tesseract,
        name,
    }
}

#[rustfmt::skip]
const KNOWN: &[Known] = &[
    known_as("af", "afr", "Afrikaans"),
    known_as("am", "amh", "Amharic"),
    known_as("ar", "ara", "Arabic"),
    known_as("as", "asm", "Assamese"),
    known_as("az", "aze", "Azerbaijani"),
    known_as("be", "bel", "Belarusian"),
    known_as("bg", "bul", "Bulgarian"),
    known_as("bn", "ben", "Bengali"),
    known_as("bo", "bod", "Tibetan"),
    known_as("br", "bre", "Breton"),
    known_as("bs", "bos", "Bosnian"),
    known_as("ca", "cat", "Catalan"),
    known_as("co", "cos", "Corsican"),
    known_as("cs", "ces", "Czech"),
    known_as("cy", "cym", "Welsh"),
    known_as("da", "dan", "Danish"),
    known_as("de", "deu", "German"),
    known_as("dv", "div", "Dhivehi"),
    known_as("dz", "dzo", "Dzongkha"),
    known_as("el", "ell", "Greek"),
    known_as("en", "eng", "English"),
    known_as("eo", "epo", "Esperanto"),
    known_as("es", "spa", "Spanish"),
    known_as("et", "est", "Estonian"),
    known_as("eu", "eus", "Basque"),
    known_as("fa", "fas", "Persian"),
    known_as("fi", "fin", "Finnish"),
    known_as("fil", "fil", "Filipino"),
    known_as("fo", "fao", "Faroese"),
    known_as("fr", "fra", "French"),
    known_as("fy", "fry", "Frisian"),
    known_as("ga", "gle", "Irish"),
    known_as("gd", "gla", "Scottish Gaelic"),
    known_as("gl", "glg", "Galician"),
    known_as("gu", "guj", "Gujarati"),
    known_as("he", "heb", "Hebrew"),
    known_as("hi", "hin", "Hindi"),
    known_as("hr", "hrv", "Croatian"),
    known_as("ht", "hat", "Haitian Creole"),
    known_as("hu", "hun", "Hungarian"),
    known_as("hy", "hye", "Armenian"),
    known_as("id", "ind", "Indonesian"),
    known_as("is", "isl", "Icelandic"),
    known_as("it", "ita", "Italian"),
    known_as("iu", "iku", "Inuktitut"),
    known_as("ja", "jpn", "Japanese"),
    known_as("jv", "jav", "Javanese"),
    known_as("ka", "kat", "Georgian"),
    known_as("kk", "kaz", "Kazakh"),
    known_as("km", "khm", "Khmer"),
    known_as("kn", "kan", "Kannada"),
    known_as("ko", "kor", "Korean"),
    known_as("ku", "kmr", "Kurdish"),
    known_as("ky", "kir", "Kyrgyz"),
    known_as("la", "lat", "Latin"),
    known_as("lb", "ltz", "Luxembourgish"),
    known_as("lo", "lao", "Lao"),
    known_as("lt", "lit", "Lithuanian"),
    known_as("lv", "lav", "Latvian"),
    known_as("mi", "mri", "Maori"),
    known_as("mk", "mkd", "Macedonian"),
    known_as("ml", "mal", "Malayalam"),
    known_as("mn", "mon", "Mongolian"),
    known_as("mr", "mar", "Marathi"),
    known_as("ms", "msa", "Malay"),
    known_as("mt", "mlt", "Maltese"),
    known_as("my", "mya", "Burmese"),
    known_as("nb", "nor", "Norwegian"),
    known_as("ne", "nep", "Nepali"),
    known_as("nl", "nld", "Dutch"),
    known_as("oc", "oci", "Occitan"),
    known_as("or", "ori", "Odia"),
    known_as("pa", "pan", "Punjabi"),
    known_as("pl", "pol", "Polish"),
    known_as("ps", "pus", "Pashto"),
    known_as("pt", "por", "Portuguese"),
    known_as("qu", "que", "Quechua"),
    known_as("ro", "ron", "Romanian"),
    known_as("ru", "rus", "Russian"),
    known_as("sa", "san", "Sanskrit"),
    known_as("sd", "snd", "Sindhi"),
    known_as("si", "sin", "Sinhala"),
    known_as("sk", "slk", "Slovak"),
    known_as("sl", "slv", "Slovenian"),
    known_as("sq", "sqi", "Albanian"),
    known_as("sr", "srp", "Serbian"),
    known_as("su", "sun", "Sundanese"),
    known_as("sv", "swe", "Swedish"),
    known_as("sw", "swa", "Swahili"),
    known_as("ta", "tam", "Tamil"),
    known_as("te", "tel", "Telugu"),
    known_as("tg", "tgk", "Tajik"),
    known_as("th", "tha", "Thai"),
    known_as("ti", "tir", "Tigrinya"),
    known_as("to", "ton", "Tongan"),
    known_as("tr", "tur", "Turkish"),
    known_as("tt", "tat", "Tatar"),
    known_as("ug", "uig", "Uyghur"),
    known_as("uk", "ukr", "Ukrainian"),
    known_as("ur", "urd", "Urdu"),
    known_as("uz", "uzb", "Uzbek"),
    known_as("vi", "vie", "Vietnamese"),
    known_as("yi", "yid", "Yiddish"),
    known_as("yo", "yor", "Yoruba"),
    known_as("zh", "chi_sim", "Chinese, simplified"),
    known_as("zh-Hant", "chi_tra", "Chinese, traditional"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn found(code: &str, installed: &[&str]) -> Option<String> {
        let installed: Vec<_> = installed.iter().map(|code| Language::of(*code)).collect();
        find(code, &installed).map(|language| language.code.clone())
    }

    #[test]
    fn a_language_is_found_however_it_is_written() {
        let tesseract = ["chi_sim", "chi_tra", "eng", "osd", "spa_old", "spa"];
        for (written, code) in [
            ("spa", "spa"),
            ("Spa", "spa"),
            ("es", "spa"),
            ("es-MX", "spa"),
            ("en_US", "eng"),
            ("spa_old", "spa_old"),
            ("zh", "chi_sim"),
            ("zh-Hant-TW", "chi_tra"),
        ] {
            assert_eq!(
                found(written, &tesseract).as_deref(),
                Some(code),
                "{written}"
            );
        }
        for unknown in ["fra", "fr", "xyz", "", "-", "e"] {
            assert_eq!(found(unknown, &tesseract), None, "{unknown}");
        }
        let windows = ["en-US", "es-ES", "zh-Hant-TW"];
        assert_eq!(found("spa", &windows).as_deref(), Some("es-ES"));
        assert_eq!(found("chi_tra", &windows).as_deref(), Some("zh-Hant-TW"));
        assert_eq!(found("zh", &windows), None);
    }

    #[test]
    fn several_can_be_written_in_any_way() {
        let of = |written| codes(written).collect::<Vec<_>>();
        assert_eq!(of("eng+spa"), ["eng", "spa"]);
        assert_eq!(of(" eng, spa  jpn,"), ["eng", "spa", "jpn"]);
        assert!(of("").is_empty());
        assert!(of("Auto").is_empty());
    }

    #[test]
    fn a_language_is_added_and_taken_away_however_it_was_written() {
        let installed: Vec<_> = ["eng", "spa", "chi_sim"].map(Language::of).into();
        let [english, spanish, chinese] = &installed[..] else {
            unreachable!();
        };
        let written = "en, spa fra";
        assert!(is_written(english, written, &installed));
        assert!(!is_written(chinese, written, &installed));
        let missing = missing(written, &installed);
        assert_eq!(missing, [Language::of("fra")]);

        let change = |written: &str, language| with_or_without(written, language, &installed);
        assert_eq!(change(written, english), "spa+fra");
        assert_eq!(change(written, &missing[0]), "en+spa");
        assert_eq!(change("spa", spanish), "");
        assert_eq!(change("", spanish), "spa");
        assert_eq!(change("auto", spanish), "spa");
        let both = if cfg!(target_os = "windows") {
            "chi_sim"
        } else {
            "en+chi_sim"
        };
        assert_eq!(change("en", chinese), both);
    }

    #[test]
    fn people_see_the_name_of_a_language() {
        let name = |code: &str| Language::of(code).name;
        assert_eq!(name("spa"), "Spanish");
        assert_eq!(name("chi_sim"), "Chinese, simplified");
        assert_eq!(name("es-ES"), "Spanish (es-ES)");
        assert_eq!(name("deu_frak"), "German (deu_frak)");
        assert_eq!(name("xyz"), "xyz");
    }
}
