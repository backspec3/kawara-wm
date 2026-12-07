//! Battery and backlight state from sysfs, and helper programs for locking.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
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

/// Starts the configured command or an installed locker. Only hyprlock needs the wallpaper.
pub fn lock(
    configured: Option<&str>,
    background: impl FnOnce() -> Option<PathBuf>,
) -> io::Result<()> {
    if let Some(command) = configured.filter(|command| !command.trim().is_empty()) {
        crate::log!("locking the screen with {command}");
        return crate::apps::spawn_shell(command);
    }
    let program = ["hyprlock", "waylock", "gtklock"]
        .into_iter()
        .find(|program| crate::apps::executable(program.as_ref()))
        .ok_or_else(|| {
            io::Error::other(crate::locale::tr("Install hyprlock to lock the screen"))
        })?;
    crate::log!("locking the screen with {program}");
    let mut command = Command::new(program);
    match program {
        "hyprlock" => {
            let background = background();
            let config = crate::lockscreen::hyprlock_config(background.is_some())?;
            command.arg("--config").arg(config);
            if let Some(dir) = background.as_deref().and_then(Path::parent) {
                command.current_dir(dir);
            }
        }
        "waylock" => {
            command.args(["-init-color", "0x101927"]);
        }
        _ => {}
    }
    crate::apps::reap_child(command.spawn()?);
    Ok(())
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
    fn configured_locker_does_not_need_the_background() {
        lock(Some("true"), || panic!("not needed")).unwrap();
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
