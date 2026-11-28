use fastcsv_core::SaveError;
use serde::{Deserialize, Serialize};

macro_rules! tr {
    ($($args:tt)*) => {
        rust_i18n::t!($($args)*).to_string()
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    Ja,
}

impl Language {
    pub fn resolve(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Ja => "ja",
            Language::Auto => system_locale(),
        }
    }
}

fn system_locale() -> &'static str {
    let locale = sys_locale::get_locale().unwrap_or_default().to_ascii_lowercase();
    if locale.starts_with("ja") { "ja" } else { "en" }
}

/// Sets the global `rust-i18n` locale (shared with `gpui-component`).
pub fn apply(language: Language) {
    rust_i18n::set_locale(language.resolve());
}

pub fn delimiter_name(delimiter: u8) -> String {
    match delimiter {
        b',' => tr!("delimiter.comma"),
        b'\t' => tr!("delimiter.tab"),
        b';' => tr!("delimiter.semicolon"),
        b'|' => tr!("delimiter.pipe"),
        other => tr!("delimiter.other", char = (other as char).to_string()),
    }
}

pub fn save_error(error: &SaveError) -> String {
    match error {
        SaveError::NoPath => tr!("error.save.no_path"),
        SaveError::Loading => tr!("error.save.loading"),
        SaveError::Busy => tr!("error.save.busy"),
        SaveError::Unencodable { encoding, value } => {
            tr!("error.save.unencodable", encoding = encoding.label(), value = format!("{value:?}"))
        }
        SaveError::Io(e) => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    const LOCALES: [&str; 2] = ["en", "ja"];

    fn keys_used_in_code() -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        for entry in std::fs::read_dir(dir).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            for marker in ["tr!(\"", "::t!(\""] {
                for (i, _) in text.match_indices(marker) {
                    let preceded_by_ident =
                        text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
                    if marker.starts_with("tr") && preceded_by_ident {
                        continue;
                    }
                    let rest = &text[i + marker.len()..];
                    let key = &rest[..rest.find('"').unwrap()];
                    keys.insert(key.to_string());
                }
            }
        }
        keys
    }

    fn placeholders(text: &str) -> BTreeSet<String> {
        text.match_indices("%{").map(|(i, _)| text[i..].split('}').next().unwrap().to_string()).collect()
    }

    #[test]
    fn every_key_used_in_code_is_translated() {
        let keys = keys_used_in_code();
        assert!(keys.len() > 50, "failed to collect i18n keys: {keys:?}");
        let backend = crate::_rust_i18n_backend();
        for key in &keys {
            for locale in LOCALES {
                assert!(backend.translate(locale, key).is_some(), "missing {locale} translation for key: {key}");
            }
        }
    }

    #[test]
    fn all_locales_have_the_same_keys_and_placeholders() {
        let backend = crate::_rust_i18n_backend();
        let en = backend.messages_for_locale("en").unwrap();
        for (key, text) in &en {
            for locale in &LOCALES[1..] {
                let translated = backend
                    .translate(locale, key)
                    .unwrap_or_else(|| panic!("missing {locale} translation for key: {key}"));
                assert_eq!(
                    placeholders(text),
                    placeholders(&translated),
                    "placeholder mismatch in {locale} for key: {key}"
                );
            }
        }
    }

    #[test]
    fn interpolation() {
        assert_eq!(
            rust_i18n::t!("msg.goto_out_of_range", line = 12, last = 5, locale = "en"),
            "Line 12 does not exist (the last line is 5)"
        );
        assert_eq!(
            rust_i18n::t!("msg.goto_out_of_range", line = 12, last = 5, locale = "ja"),
            "12 行目はありません（最後は 5 行目）"
        );
    }
}
