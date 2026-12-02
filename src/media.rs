//! Volume keys through WirePlumber, with on-screen feedback.

use crate::{
    events::{Event, Events, OsdKind},
    log, MediaKey,
};
use std::{process::Command, thread};

/// Parses `wpctl get-volume` output such as `Volume: 0.45 [MUTED]`.
pub fn parse_volume(output: &str) -> Option<(u8, bool)> {
    let value = output.trim().strip_prefix("Volume:")?.trim();
    let number = value.split_whitespace().next()?.parse::<f32>().ok()?;
    Some((
        (number * 100.0).round().clamp(0.0, 150.0) as u8,
        value.contains("[MUTED]"),
    ))
}

fn wpctl(args: &[&str]) -> Result<String, String> {
    let output = Command::new("wpctl")
        .args(args)
        .output()
        .map_err(|error| format!("wpctl: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

pub fn volume(key: MediaKey, events: Events) {
    thread::spawn(move || {
        let (target, kind) = match key {
            MediaKey::MicMute => ("@DEFAULT_AUDIO_SOURCE@", OsdKind::Microphone),
            _ => ("@DEFAULT_AUDIO_SINK@", OsdKind::Volume),
        };
        let result = match key {
            MediaKey::VolumeUp => wpctl(&["set-volume", "-l", "1.0", target, "5%+"])
                .and_then(|_| wpctl(&["set-mute", target, "0"])),
            MediaKey::VolumeDown => wpctl(&["set-volume", target, "5%-"]),
            MediaKey::Mute | MediaKey::MicMute => wpctl(&["set-mute", target, "toggle"]),
            _ => return,
        };
        if let Err(error) = result {
            log!("volume: {error}");
            events.send(Event::Error(error));
            return;
        }
        if let Some((value, muted)) = wpctl(&["get-volume", target])
            .ok()
            .and_then(|output| parse_volume(&output))
        {
            events.send(Event::Osd {
                kind,
                value: value.min(100),
                muted,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::parse_volume;

    #[test]
    fn parses_wpctl_volume() {
        assert_eq!(parse_volume("Volume: 0.45\n"), Some((45, false)));
        assert_eq!(parse_volume("Volume: 1.00 [MUTED]"), Some((100, true)));
        assert_eq!(parse_volume("nonsense"), None);
    }
}
