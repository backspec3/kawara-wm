//! How often and how recently each application was launched, for ordering the launcher.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

const DAY: f64 = 86_400.0;
/// A launch counts half as much after this many days.
const HALF_WEIGHT_DAYS: f64 = 7.0;
const MAX_ENTRIES: usize = 500;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
struct Entry {
    count: u32,
    last: u64,
}

#[derive(Default)]
pub struct History {
    entries: HashMap<String, Entry>,
    path: Option<PathBuf>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

impl History {
    pub fn load() -> Self {
        let path = crate::log::state_dir().map(|dir| dir.join("launches.json"));
        let entries = path
            .as_ref()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self { entries, path }
    }

    /// Higher for apps launched often and recently; zero for apps never launched.
    pub fn score_at(&self, key: &str, now: u64) -> f64 {
        self.entries.get(key).map_or(0.0, |entry| {
            let age_days = now.saturating_sub(entry.last) as f64 / DAY;
            f64::from(entry.count) / (1.0 + age_days / HALF_WEIGHT_DAYS)
        })
    }

    pub fn score(&self, key: &str) -> f64 {
        self.score_at(key, now())
    }

    pub fn record_at(&mut self, key: &str, now: u64) {
        let entry = self.entries.entry(key.to_owned()).or_insert(Entry {
            count: 0,
            last: now,
        });
        entry.count = entry.count.saturating_add(1);
        entry.last = now;
        if self.entries.len() > MAX_ENTRIES {
            // Forget the least valuable entries.
            let mut scored: Vec<_> = self
                .entries
                .keys()
                .map(|key| (self.score_at(key, now), key.clone()))
                .collect();
            scored.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, key) in scored.into_iter().take(self.entries.len() - MAX_ENTRIES) {
                self.entries.remove(&key);
            }
        }
    }

    pub fn record(&mut self, key: &str) {
        self.record_at(key, now());
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(text) = serde_json::to_string(&self.entries) {
                let temporary = path.with_extension("json.tmp");
                if fs::write(&temporary, text).is_ok() {
                    let _ = fs::rename(temporary, path);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequent_and_recent_launches_score_higher() {
        let mut history = History::default();
        let now = 100 * DAY as u64;
        for _ in 0..3 {
            history.record_at("often", now - 30 * DAY as u64);
        }
        history.record_at("today", now);
        history.record_at("old", now - 70 * DAY as u64);
        assert!(history.score_at("today", now) > history.score_at("old", now));
        assert!(history.score_at("often", now) > history.score_at("old", now));
        assert_eq!(history.score_at("never", now), 0.0);
        assert!((history.score_at("today", now) - 1.0).abs() < 1e-9);
    }
}
