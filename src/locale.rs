use std::{env, sync::OnceLock};

pub fn japanese() -> bool {
    static JAPANESE: OnceLock<bool> = OnceLock::new();
    *JAPANESE.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|key| env::var(key).ok().filter(|value| !value.is_empty()))
            .is_some_and(|locale| locale.split(['_', '.', '@']).next() == Some("ja"))
    })
}

pub fn text<'a>(english: &'a str, japanese: &'a str) -> &'a str {
    if self::japanese() {
        japanese
    } else {
        english
    }
}
