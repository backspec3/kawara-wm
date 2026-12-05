//! Battery and backlight state from sysfs, and helper programs for locking.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub full: bool,
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
}

fn number(path: &Path) -> Option<u64> {
    read(path)?.parse().ok()
}

/// Combines all system batteries (peripheral batteries such as mice are ignored).
pub fn battery_in(root: &Path) -> Option<Battery> {
    let mut now = 0u64;
    let mut full = 0u64;
    let mut percents = Vec::new();
    let mut charging = false;
    let mut all_full = true;
    let mut found = false;
    for entry in fs::read_dir(root).ok()?.flatten() {
        let dir = entry.path();
        if read(&dir.join("type")).as_deref() != Some("Battery")
            || read(&dir.join("scope")).as_deref() == Some("Device")
            || read(&dir.join("present")).as_deref() == Some("0")
        {
            continue;
        }
        found = true;
        let status = read(&dir.join("status")).unwrap_or_default();
        charging |= status == "Charging";
        all_full &= status == "Full" || status == "Not charging";
        let pair = [("energy_now", "energy_full"), ("charge_now", "charge_full")]
            .into_iter()
            .find_map(|(n, f)| Some((number(&dir.join(n))?, number(&dir.join(f))?)));
        if let Some((n, f)) = pair.filter(|(_, f)| *f > 0) {
            now += n;
            full += f;
        } else if let Some(capacity) = number(&dir.join("capacity")) {
            percents.push(capacity.min(100));
        }
    }
    if !found {
        return None;
    }
    let percent = if let Some(percent) = (now * 100).checked_div(full) {
        percent.min(100)
    } else if !percents.is_empty() {
        percents.iter().sum::<u64>() / percents.len() as u64
    } else {
        return None;
    };
    Some(Battery {
        percent: percent as u8,
        charging,
        full: all_full && !charging,
    })
}

pub fn battery() -> Option<Battery> {
    battery_in(Path::new("/sys/class/power_supply"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backlight {
    pub name: String,
    pub path: PathBuf,
    pub max: u32,
}

impl Backlight {
    pub fn current(&self) -> Option<u32> {
        number(&self.path.join("brightness")).map(|value| value as u32)
    }

    pub fn percent(&self, value: u32) -> u8 {
        (u64::from(value) * 100 / u64::from(self.max.max(1))).min(100) as u8
    }

    /// The next raw value for a step of `delta` percent, never turning the screen fully off.
    pub fn step(&self, current: u32, delta: i32) -> u32 {
        let max = i64::from(self.max.max(1));
        let percent = i64::from(self.percent(current)) + i64::from(delta);
        let minimum = (max / 100).max(1);
        (percent.clamp(0, 100) * max / 100).clamp(minimum, max) as u32
    }
}

/// Finds the backlight to control, preferring the configured name, then raw, platform and
/// firmware devices.
pub fn backlight(preferred: Option<&str>) -> Option<Backlight> {
    let mut found: Vec<(u8, Backlight)> = fs::read_dir("/sys/class/backlight")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let max = number(&path.join("max_brightness"))? as u32;
            let rank = match read(&path.join("type")).as_deref() {
                _ if preferred == Some(name.as_str()) => 0,
                Some("raw") => 1,
                Some("platform") => 2,
                _ => 3,
            };
            (max > 0).then_some((rank, Backlight { name, path, max }))
        })
        .collect();
    found.sort_by_key(|(rank, backlight)| (*rank, backlight.name.clone()));
    found.into_iter().next().map(|(_, backlight)| backlight)
}

/// The command used to lock the screen. `background` is asked for a picture only
/// when the built-in swaylock command is used.
pub fn lock_command(
    configured: Option<&str>,
    background: impl FnOnce() -> Option<PathBuf>,
) -> Option<String> {
    if let Some(command) = configured.filter(|command| !command.trim().is_empty()) {
        return Some(command.to_owned());
    }
    let program = ["swaylock", "waylock", "gtklock"]
        .into_iter()
        .find(|program| crate::apps::executable(program.as_ref()))?;
    Some(match program {
        "swaylock" => swaylock_command(background().as_deref()),
        "waylock" => "waylock -init-color 0x101927".into(),
        _ => "gtklock".into(),
    })
}

/// Keeps the ring visible while idle so the locked screen is recognisable, and shows
/// failed attempts, the keyboard layout and Caps Lock to help with typing the password.
fn swaylock_command(background: Option<&Path>) -> String {
    let mut command = String::from("swaylock -c 101927");
    if let Some(path) = background {
        command.push_str(" -s fill -i ");
        command.push_str(&shell_quote(&path.to_string_lossy()));
    }
    command.push_str(" --indicator-idle-visible -F -k -l -e");
    command
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Known polkit authentication agents, in order of preference.
pub fn polkit_agent(configured: Option<&str>) -> Option<String> {
    match configured {
        Some("none") => return None,
        Some(command) if command != "auto" && !command.is_empty() => {
            return Some(command.to_owned())
        }
        _ => {}
    }
    [
        "/usr/libexec/polkit-gnome-authentication-agent-1",
        "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
        "/usr/libexec/polkit-mate-authentication-agent-1",
        "/usr/lib/mate-polkit/polkit-mate-authentication-agent-1",
        "/usr/libexec/xfce-polkit",
        "/usr/libexec/kf6/polkit-kde-authentication-agent-1",
        "/usr/lib/x86_64-linux-gnu/libexec/polkit-kde-authentication-agent-1",
        "/usr/bin/lxpolkit",
        "/usr/bin/lxqt-policykit-agent",
    ]
    .into_iter()
    .find(|path| Path::new(path).is_file())
    .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_batteries_and_ignores_peripherals() {
        let root = std::env::temp_dir().join(format!("kawarawm-power-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |name: &str, files: &[(&str, &str)]| {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, value) in files {
                fs::write(dir.join(file), value).unwrap();
            }
        };
        write(
            "BAT0",
            &[
                ("type", "Battery"),
                ("status", "Discharging"),
                ("energy_now", "30"),
                ("energy_full", "100"),
            ],
        );
        write(
            "BAT1",
            &[
                ("type", "Battery"),
                ("status", "Charging"),
                ("energy_now", "50"),
                ("energy_full", "100"),
            ],
        );
        write(
            "hidpp_battery_0",
            &[("type", "Battery"), ("scope", "Device"), ("capacity", "5")],
        );
        write("AC", &[("type", "Mains"), ("online", "1")]);
        assert_eq!(
            battery_in(&root),
            Some(Battery {
                percent: 40,
                charging: true,
                full: false
            })
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn swaylock_shows_the_background_and_indicator() {
        assert_eq!(
            swaylock_command(Some(Path::new("/home/a b/it's/lock.png"))),
            "swaylock -c 101927 -s fill -i '/home/a b/it'\\''s/lock.png' \
             --indicator-idle-visible -F -k -l -e"
        );
        assert_eq!(
            swaylock_command(None),
            "swaylock -c 101927 --indicator-idle-visible -F -k -l -e"
        );
        assert_eq!(
            lock_command(Some("gtklock -d"), || panic!("not needed")).as_deref(),
            Some("gtklock -d")
        );
    }

    #[test]
    fn brightness_steps_stay_above_zero() {
        let backlight = Backlight {
            name: "test".into(),
            path: PathBuf::new(),
            max: 1000,
        };
        assert_eq!(backlight.step(500, 5), 550);
        assert_eq!(backlight.step(30, -5), 10);
        assert_eq!(backlight.step(990, 5), 1000);
    }
}
