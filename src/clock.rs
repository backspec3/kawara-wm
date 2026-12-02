use crate::locale::{japanese, text as tr};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    fn tzset();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl LocalTime {
    pub fn now() -> Self {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()) as libc::time_t;
        // localtime_r only writes to the caller-provided struct.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe {
            tzset();
            libc::localtime_r(&seconds, &mut tm);
        }
        Self {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            weekday: tm.tm_wday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
        }
    }

    pub fn minutes(&self) -> u32 {
        self.hour * 60 + self.minute
    }

    /// The panel clock, such as `12/1 (火) 21:05` or `Tue Dec 1  21:05`.
    pub fn panel(&self, twelve_hour: bool) -> String {
        let time = if twelve_hour {
            let hour = match self.hour % 12 {
                0 => 12,
                hour => hour,
            };
            let suffix = if self.hour < 12 { "AM" } else { "PM" };
            if japanese() {
                format!(
                    "{}{hour}:{:02}",
                    if self.hour < 12 { "午前" } else { "午後" },
                    self.minute
                )
            } else {
                format!("{hour}:{:02} {suffix}", self.minute)
            }
        } else {
            format!("{:02}:{:02}", self.hour, self.minute)
        };
        if japanese() {
            const DAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
            format!(
                "{}/{} ({}) {time}",
                self.month,
                self.day,
                DAYS[self.weekday as usize % 7]
            )
        } else {
            const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            format!(
                "{} {} {}  {time}",
                DAYS[self.weekday as usize % 7],
                MONTHS[(self.month as usize).saturating_sub(1) % 12],
                self.day
            )
        }
    }

    /// The long date shown above the notification list.
    pub fn date(&self) -> String {
        if japanese() {
            const DAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
            format!(
                "{}年{}月{}日 {}曜日",
                self.year,
                self.month,
                self.day,
                DAYS[self.weekday as usize % 7]
            )
        } else {
            const DAYS: [&str; 7] = [
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
                "Thursday",
                "Friday",
                "Saturday",
            ];
            format!(
                "{}, {}-{:02}-{:02}",
                DAYS[self.weekday as usize % 7],
                self.year,
                self.month,
                self.day
            )
        }
    }

    /// A file name friendly timestamp such as `2026-12-01_21-05-09`.
    pub fn stamp(&self) -> String {
        format!(
            "{}-{:02}-{:02}_{:02}-{:02}-{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    pub fn log_stamp(&self) -> String {
        format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// The moment the wall clock reaches the next minute.
pub fn next_minute() -> Instant {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let into_minute = Duration::from_millis((now.as_millis() % 60_000) as u64);
    Instant::now() + Duration::from_secs(60).saturating_sub(into_minute) + Duration::from_millis(20)
}

/// Parses `HH:MM` into minutes after midnight.
pub fn parse_hhmm(value: &str) -> Option<u32> {
    let (hour, minute) = value.trim().split_once(':')?;
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// Whether `now` lies in the daily window from `start` to `end`, which may wrap past midnight.
pub fn within(now: u32, start: u32, end: u32) -> bool {
    if start <= end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

pub fn relative(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    match minutes {
        0 => tr("now", "たった今").into(),
        1..=59 => {
            if japanese() {
                format!("{minutes}分前")
            } else {
                format!("{minutes} min ago")
            }
        }
        _ => {
            let hours = minutes / 60;
            if japanese() {
                format!("{hours}時間前")
            } else {
                format!("{hours} h ago")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times_and_wraps_windows_past_midnight() {
        assert_eq!(parse_hhmm("20:00"), Some(1200));
        assert_eq!(parse_hhmm("6:30"), Some(390));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("noon"), None);
        assert!(within(1300, 1200, 390));
        assert!(within(100, 1200, 390));
        assert!(!within(600, 1200, 390));
        assert!(within(600, 540, 1020));
        assert!(!within(1100, 540, 1020));
    }

    #[test]
    fn formats_twelve_and_twenty_four_hour_clocks() {
        let time = LocalTime {
            year: 2026,
            month: 12,
            day: 1,
            weekday: 2,
            hour: 0,
            minute: 5,
            second: 9,
        };
        assert!(time.panel(false).ends_with("00:05"));
        assert!(time.panel(true).contains("12:05"));
        assert_eq!(time.stamp(), "2026-12-01_00-05-09");
    }
}
