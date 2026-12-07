//! The zcall locale dictionary, loaded once at process start.

use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Locale {
    Vi,
    En,
}

impl Locale {
    #[must_use]
    pub fn parse(value: &str) -> Self {
        if value == "en" {
            Self::En
        } else {
            Self::Vi
        }
    }
}

#[derive(Deserialize)]
struct LocaleFile {
    messages: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
struct Entry {
    vi: String,
    en: String,
}

#[derive(Default, Debug)]
pub struct Params {
    pub inviter: String,
    pub duration: Option<u64>,
    pub count: Option<u32>,
    pub names: Vec<String>,
}

pub struct I18n {
    entries: BTreeMap<String, Entry>,
    locale: Locale,
}

impl I18n {
    #[must_use]
    pub fn load(locale: Locale) -> Self {
        let source = include_str!("locale.json");
        let mut entries = BTreeMap::new();
        if let Ok(file) = serde_json::from_str::<LocaleFile>(source) {
            for (key, entry) in file.messages {
                let key = key.strip_prefix("zcall.").unwrap_or(&key).to_owned();
                entries.insert(key, entry);
            }
        }
        Self { entries, locale }
    }

    #[must_use]
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    pub const fn set_locale(&mut self, locale: Locale) {
        self.locale = locale;
    }

    #[must_use]
    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries
            .get(key)
            .map_or(key, |entry| match self.locale {
                Locale::Vi => &entry.vi,
                Locale::En => &entry.en,
            })
    }

    /// Expands `{name}` placeholders. Used when call state changes, not per frame.
    #[must_use]
    pub fn t(&self, key: &str, params: &Params) -> String {
        let template = self.tr(key);
        let mut out = String::with_capacity(template.len() + 32);
        let mut rest = template;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let Some(end) = rest[start..].find('}') else {
                out.push_str(&rest[start..]);
                return out;
            };
            let name = &rest[start + 1..start + end];
            match name {
                "inviter" => out.push_str(&params.inviter),
                "count" => {
                    if let Some(count) = params.count {
                        out.push_str(&count.to_string());
                    }
                }
                "duration" => {
                    if let Some(duration) = params.duration {
                        out.push_str(&duration.to_string());
                    }
                }
                "names" => {
                    for (index, name) in params.names.iter().enumerate() {
                        if index > 0 {
                            out.push_str(", ");
                        }
                        if name.is_empty() {
                            out.push_str(self.tr("member"));
                        } else {
                            out.push_str(name);
                        }
                    }
                }
                _ => {}
            }
            rest = &rest[start + end + 1..];
        }
        out.push_str(rest);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_both_shipped_locales() {
        let mut i18n = I18n::load(Locale::Vi);
        assert_eq!(i18n.tr("end"), "Kết thúc");
        i18n.set_locale(Locale::En);
        assert_eq!(i18n.tr("end"), "End call");
    }

    #[test]
    fn expands_invite_counts_and_durations() {
        let i18n = I18n::load(Locale::En);
        let text = i18n.t(
            "groupParticipants",
            &Params {
                count: Some(3),
                names: vec!["An".into(), "Bình".into()],
                ..Params::default()
            },
        );
        assert_eq!(text, "3 people: You, An, Bình");

        let text = i18n.t(
            "endedWithDuration",
            &Params {
                duration: Some(12),
                ..Params::default()
            },
        );
        assert_eq!(text, "Ended — 12 s");
    }
}
