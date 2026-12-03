//! User interface translations.
//!
//! The English text in the source is the message id. `po/<language>.po` holds the
//! translations for one language in gettext PO format and is compiled into the binary.
//! Run `scripts/update-translations` after changing translatable text.

use std::{collections::HashMap, env, fmt::Display, sync::OnceLock};

/// Every bundled translation. Add a line here when adding `po/<language>.po`.
const CATALOGS: &[(&str, &str)] = &[("ja", include_str!("../po/ja.po"))];

/// Translates `english` into the user's language, or returns it unchanged.
pub fn tr(english: &str) -> &str {
    catalog().get(english).map_or(english, String::as_str)
}

/// Translates a message with `{name}` placeholders and fills them in:
/// `tr!("{count} windows", count = n)`.
#[macro_export]
macro_rules! tr {
    ($text:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::locale::fill(
            $crate::locale::tr($text),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+],
        )
    };
}

/// Replaces each `{name}` in `template` with its value. Unknown names stay as written.
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut result = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let value = after.find('}').and_then(|end| {
            let name = &after[..end];
            values
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (end, value))
        });
        match value {
            Some((end, value)) => {
                result.push_str(&value.to_string());
                rest = &after[end + 1..];
            }
            None => {
                result.push('{');
                rest = after;
            }
        }
    }
    result.push_str(rest);
    result
}

/// The bundled language in use, such as `ja`, or `None` for English.
pub fn language() -> Option<&'static str> {
    static LANGUAGE: OnceLock<Option<&str>> = OnceLock::new();
    *LANGUAGE.get_or_init(|| {
        requested().iter().find_map(|wanted| {
            CATALOGS
                .iter()
                .find(|(code, _)| code == wanted)
                .map(|(code, _)| *code)
        })
    })
}

/// The translations of the language in use, keyed by English text.
pub fn catalog() -> &'static HashMap<String, String> {
    static CATALOG: OnceLock<HashMap<String, String>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        language()
            .and_then(|code| CATALOGS.iter().find(|(name, _)| *name == code))
            .map(|(_, source)| parse_po(source))
            .unwrap_or_default()
    })
}

/// The user's preferred locales, most wanted first, such as `["pt_BR", "pt"]`.
/// Follows gettext: `LANGUAGE` is a colon-separated list that applies unless the
/// locale from `LC_ALL`, `LC_MESSAGES` or `LANG` is unset, `C` or `POSIX`.
pub fn requested() -> &'static [String] {
    static REQUESTED: OnceLock<Vec<String>> = OnceLock::new();
    REQUESTED.get_or_init(|| preferred_locales(|key| env::var(key).ok()))
}

fn preferred_locales(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let set = |key: &str| var(key).filter(|value| !value.is_empty());
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set) else {
        return Vec::new();
    };
    let base = |value: &str| {
        value
            .split(['.', '@'])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    if matches!(base(&locale).as_str(), "C" | "POSIX") {
        return Vec::new();
    }
    let mut result = Vec::new();
    let languages = set("LANGUAGE").unwrap_or_default();
    for name in languages.split(':').chain([locale.as_str()]) {
        let full = base(name);
        let short = full.split('_').next().unwrap_or_default().to_owned();
        for candidate in [full, short] {
            if !candidate.is_empty() && !result.contains(&candidate) {
                result.push(candidate);
            }
        }
    }
    result
}

/// Reads the translated, non-fuzzy messages of a PO file. Plural forms and
/// message contexts are not used by KawaraWM and are skipped.
fn parse_po(source: &str) -> HashMap<String, String> {
    #[derive(Default)]
    struct Entry {
        id: String,
        text: String,
        fuzzy: bool,
        skip: bool,
    }
    enum Field {
        None,
        Id,
        Text,
        Other,
    }
    let mut messages = HashMap::new();
    let mut entry = Entry::default();
    let mut field = Field::None;
    let mut finish = |entry: &mut Entry| {
        let done = std::mem::take(entry);
        if !done.id.is_empty() && !done.text.is_empty() && !done.fuzzy && !done.skip {
            messages.insert(done.id, done.text);
        }
    };
    for line in source.lines().map(str::trim) {
        if line.is_empty() {
            finish(&mut entry);
            field = Field::None;
        } else if let Some(flags) = line.strip_prefix("#,") {
            entry.fuzzy |= flags.split(',').any(|flag| flag.trim() == "fuzzy");
        } else if line.starts_with('#') {
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            if matches!(field, Field::Text) {
                finish(&mut entry);
            }
            entry.id = unquote(rest);
            field = Field::Id;
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            entry.text = unquote(rest);
            field = Field::Text;
        } else if line.starts_with('"') {
            match field {
                Field::Id => entry.id.push_str(&unquote(line)),
                Field::Text => entry.text.push_str(&unquote(line)),
                Field::None | Field::Other => {}
            }
        } else {
            // msgctxt, msgid_plural and msgstr[n]
            entry.skip = true;
            field = Field::Other;
        }
    }
    finish(&mut entry);
    messages
}

fn unquote(quoted: &str) -> String {
    let inner = quoted
        .trim()
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_default();
    let mut result = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => result.push('\n'),
            Some('t') => result.push('\t'),
            Some(other) => result.push(other),
            None => {}
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs, path::Path};

    #[test]
    fn follows_gettext_locale_precedence() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(
            preferred_locales(env(&[("LANG", "ja_JP.UTF-8")])),
            ["ja_JP", "ja"]
        );
        assert_eq!(
            preferred_locales(env(&[("LANG", "en_US.UTF-8"), ("LC_ALL", "pt_BR.UTF-8")])),
            ["pt_BR", "pt"]
        );
        assert_eq!(
            preferred_locales(env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "de:fr_CA")])),
            ["de", "fr_CA", "fr", "en_US", "en"]
        );
        assert!(preferred_locales(env(&[("LANG", "C.UTF-8"), ("LANGUAGE", "ja")])).is_empty());
        assert!(preferred_locales(env(&[("LANGUAGE", "ja")])).is_empty());
    }

    #[test]
    fn fills_named_placeholders() {
        assert_eq!(
            fill("{a} of {b}, {missing} {", &[("a", &1), ("b", &"two")]),
            "1 of two, {missing} {"
        );
    }

    #[test]
    fn parses_po_entries() {
        let source = r#"
msgid ""
msgstr "Content-Type: text/plain; charset=UTF-8\n"

#: src/main.rs
msgid "Hello"
msgstr "こんにちは"

msgid ""
"Multi "
"line"
msgstr "複数\n行"

#, fuzzy
msgid "Unsure"
msgstr "未確認"

msgid "Untranslated"
msgstr ""

msgctxt "menu"
msgid "Open"
msgstr "開く"
"#;
        let messages = parse_po(source);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages["Hello"], "こんにちは");
        assert_eq!(messages["Multi line"], "複数\n行");
    }

    /// Every string literal passed to `tr(` or `tr!(` in the source tree.
    fn source_messages() -> BTreeSet<String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<_> = fs::read_dir(root.join("src"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect();
        files.push(root.join("data/settings.py"));
        let mut messages = BTreeSet::new();
        for path in files {
            let source = fs::read_to_string(&path).unwrap();
            for (index, _) in source.match_indices("tr") {
                let before = source[..index].chars().next_back();
                let line_start = source[..index].rfind('\n').map_or(0, |i| i + 1);
                let line = source[line_start..index].trim_start();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    || line.starts_with("//")
                    || line.starts_with('#')
                {
                    continue;
                }
                let rest = &source[index + 2..];
                let rest = rest.strip_prefix('!').unwrap_or(rest);
                let Some(rest) = rest.strip_prefix('(') else {
                    continue;
                };
                let rest = rest.trim_start();
                if !rest.starts_with('"') {
                    continue;
                }
                let mut end = 1;
                let bytes = rest.as_bytes();
                while bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                messages.insert(unquote(&rest[..=end]));
            }
        }
        messages
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(name, _)| name))
            .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .collect()
    }

    /// The placeholders a translation of each message may use: those of the English
    /// text and those that the translator notes in the template name.
    fn allowed_placeholders() -> HashMap<String, BTreeSet<String>> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let template = fs::read_to_string(root.join("po/kawarawm.pot")).unwrap();
        let mut result = HashMap::new();
        let mut notes = String::new();
        for line in template.lines() {
            if let Some(note) = line.strip_prefix("#.") {
                notes.push_str(note);
            } else if let Some(id) = line.strip_prefix("msgid ") {
                let id = unquote(id);
                let names = placeholders(&id)
                    .into_iter()
                    .chain(placeholders(&notes))
                    .map(str::to_owned)
                    .collect();
                result.insert(id, names);
                notes.clear();
            }
        }
        result
    }

    #[test]
    fn bundled_catalogs_are_listed_and_use_known_placeholders() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files: Vec<_> = fs::read_dir(root.join("po"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "po"))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        files.sort();
        let mut listed: Vec<_> = CATALOGS.iter().map(|(code, _)| code.to_string()).collect();
        listed.sort();
        assert_eq!(files, listed, "list every po/*.po file in CATALOGS");
        let allowed = allowed_placeholders();
        for (code, source) in CATALOGS {
            for (id, text) in parse_po(source) {
                let Some(allowed) = allowed.get(&id) else {
                    continue;
                };
                let unknown: Vec<_> = placeholders(&text)
                    .into_iter()
                    .filter(|name| !allowed.contains(*name))
                    .collect();
                assert!(
                    unknown.is_empty(),
                    "{code}.po uses unknown placeholders {unknown:?} in {text:?}"
                );
            }
        }
    }

    #[test]
    fn template_and_japanese_cover_every_message() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let template = fs::read_to_string(root.join("po/kawarawm.pot")).unwrap();
        let template: BTreeSet<_> = template
            .lines()
            .filter_map(|line| line.strip_prefix("msgid "))
            .map(unquote)
            .collect();
        let japanese = parse_po(CATALOGS[0].1);
        let missing: Vec<_> = source_messages()
            .into_iter()
            .filter(|id| !template.contains(id) || !japanese.contains_key(id))
            .collect();
        assert!(
            missing.is_empty(),
            "run scripts/update-translations and translate into po/ja.po: {missing:?}"
        );
    }
}
