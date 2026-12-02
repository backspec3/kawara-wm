//! Notification state. The D-Bus server lives in `bus.rs`.

use std::time::{Duration, Instant};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_VISIBLE: usize = 4;
const MAX_HISTORY: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    /// (key, label) pairs. The "default" key is invoked by clicking the toast.
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    /// A 0–100 progress value, used for volume and brightness feedback.
    pub value: Option<u8>,
    pub desktop_entry: Option<String>,
    pub transient: bool,
    /// Requested timeout: None means the server default, Some(ZERO) means never expire.
    pub timeout: Option<Duration>,
    /// Internal notifications do not emit D-Bus signals.
    pub internal: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

struct Active {
    notification: Notification,
    created: Instant,
    expires: Option<Instant>,
}

#[derive(Default)]
pub struct Notifications {
    active: Vec<Active>,
    history: Vec<(Notification, Instant)>,
    pub do_not_disturb: bool,
    pub unread: usize,
    next_internal: u32,
    revision: u64,
}

impl Notifications {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Adds or replaces a notification. Returns ids that must be reported as closed because
    /// they were pushed out of the visible stack.
    pub fn add(&mut self, notification: Notification, now: Instant) {
        self.revision += 1;
        let timeout = match notification.timeout {
            _ if notification.urgency == Urgency::Critical && notification.value.is_none() => None,
            Some(timeout) if timeout.is_zero() => None,
            Some(timeout) => Some(timeout),
            None => Some(DEFAULT_TIMEOUT),
        };
        if !notification.transient && !notification.internal {
            self.history
                .retain(|(known, _)| known.id != notification.id);
            self.history.insert(0, (notification.clone(), now));
            self.history.truncate(MAX_HISTORY);
        }
        let suppressed = self.do_not_disturb
            && notification.urgency != Urgency::Critical
            && notification.value.is_none();
        if let Some(active) = self
            .active
            .iter_mut()
            .find(|active| active.notification.id == notification.id)
        {
            active.notification = notification;
            active.expires = timeout.map(|timeout| now + timeout);
            return;
        }
        if suppressed {
            self.unread += 1;
            return;
        }
        if !notification.internal {
            self.unread += 1;
        }
        self.active.push(Active {
            notification,
            created: now,
            expires: timeout.map(|timeout| now + timeout),
        });
    }

    pub fn set_actions(&mut self, id: u32, actions: Vec<(String, String)>) {
        if let Some(active) = self
            .active
            .iter_mut()
            .find(|active| active.notification.id == id)
        {
            active.notification.actions = actions;
            self.revision += 1;
        }
    }

    pub fn internal_id(&mut self) -> u32 {
        // Internal ids count down from u32::MAX so they never collide with D-Bus ids.
        self.next_internal += 1;
        u32::MAX - self.next_internal
    }

    pub fn close(&mut self, id: u32) -> Option<Notification> {
        let index = self
            .active
            .iter()
            .position(|active| active.notification.id == id)?;
        self.revision += 1;
        Some(self.active.remove(index).notification)
    }

    pub fn remove_from_history(&mut self, id: u32) {
        self.history.retain(|(known, _)| known.id != id);
        self.revision += 1;
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.unread = 0;
        self.revision += 1;
    }

    /// Closes everything on screen; returns the closed notifications.
    pub fn dismiss_all(&mut self) -> Vec<Notification> {
        self.revision += 1;
        self.active
            .drain(..)
            .map(|active| active.notification)
            .collect()
    }

    pub fn expire(&mut self, now: Instant) -> Vec<Notification> {
        let mut expired = Vec::new();
        self.active.retain(|active| {
            let keep = active.expires.is_none_or(|deadline| deadline > now);
            if !keep {
                expired.push(active.notification.clone());
            }
            keep
        });
        if !expired.is_empty() {
            self.revision += 1;
        }
        expired
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.visible().filter_map(|active| active.expires).min()
    }

    fn visible(&self) -> impl Iterator<Item = &Active> {
        // Newest first, critical notifications always included.
        self.active.iter().rev().take(MAX_VISIBLE)
    }

    pub fn shown(&self) -> Vec<&Notification> {
        self.visible().map(|active| &active.notification).collect()
    }

    pub fn history(&self) -> impl Iterator<Item = (&Notification, Instant)> {
        self.history
            .iter()
            .map(|(notification, at)| (notification, *at))
    }

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn age(&self, id: u32, now: Instant) -> Option<Duration> {
        self.active
            .iter()
            .find(|active| active.notification.id == id)
            .map(|active| now.saturating_duration_since(active.created))
    }

    pub fn mark_read(&mut self) {
        if self.unread != 0 {
            self.unread = 0;
            self.revision += 1;
        }
    }
}

/// Removes the small HTML subset allowed in notification bodies.
pub fn strip_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                let mut tag = String::new();
                for next in chars.by_ref() {
                    if next == '>' {
                        break;
                    }
                    tag.push(next);
                }
                let name = tag.trim_start_matches('/').to_lowercase();
                if name.starts_with("br") || name == "p" {
                    out.push('\n');
                }
            }
            '&' => {
                let mut entity = String::new();
                while let Some(&next) = chars.peek() {
                    if next == ';' || entity.len() > 8 {
                        break;
                    }
                    entity.push(next);
                    chars.next();
                }
                if chars.peek() == Some(&';') {
                    chars.next();
                    out.push_str(match entity.as_str() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" | "#39" => "'",
                        "nbsp" => " ",
                        _ => "",
                    });
                } else {
                    out.push('&');
                    out.push_str(&entity);
                }
            }
            _ => out.push(c),
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(id: u32) -> Notification {
        Notification {
            id,
            app_name: "app".into(),
            summary: format!("n{id}"),
            body: String::new(),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            value: None,
            desktop_entry: None,
            transient: false,
            timeout: None,
            internal: false,
        }
    }

    #[test]
    fn replaces_expires_and_keeps_history() {
        let now = Instant::now();
        let mut state = Notifications::default();
        state.add(notification(1), now);
        let mut replacement = notification(1);
        replacement.summary = "again".into();
        state.add(replacement, now);
        assert_eq!(state.shown().len(), 1);
        assert_eq!(state.shown()[0].summary, "again");
        assert_eq!(state.history_len(), 1);
        let mut sticky = notification(2);
        sticky.timeout = Some(Duration::ZERO);
        state.add(sticky, now);
        let expired = state.expire(now + DEFAULT_TIMEOUT);
        assert_eq!(expired.len(), 1);
        assert_eq!(state.shown()[0].id, 2);
        assert_eq!(state.next_deadline(), None);
    }

    #[test]
    fn do_not_disturb_hides_all_but_critical() {
        let now = Instant::now();
        let mut state = Notifications {
            do_not_disturb: true,
            ..Notifications::default()
        };
        state.add(notification(1), now);
        let mut critical = notification(2);
        critical.urgency = Urgency::Critical;
        state.add(critical, now);
        assert_eq!(state.shown().len(), 1);
        assert_eq!(state.shown()[0].id, 2);
        assert_eq!(state.history_len(), 2);
    }

    #[test]
    fn strips_markup() {
        assert_eq!(
            strip_markup("<b>Hello</b> &amp; <a href=\"x\">bye</a><br/>next &copy;"),
            "Hello & bye\nnext"
        );
        assert_eq!(strip_markup("a & b"), "a & b");
    }
}
