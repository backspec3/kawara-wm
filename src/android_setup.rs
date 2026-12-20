use super::{config_value, elevate, privileged_output, Host, Image, Status, WAYDROID};
use crate::locale::{self, tr};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::Path,
    process::{Output, Stdio},
    thread,
    time::{Duration, Instant},
};

const CONNECTIVITY_URL: &str = "https://connectivitycheck.gstatic.com/generate_204";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Firewall {
    Ufw,
    Firewalld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Network {
    Online,
    HostUnreachable,
    AndroidNotRunning,
    NoAddress,
    Dns,
    Https,
    Unknown,
}

pub(super) fn ubuntu_suite(release: &str) -> Option<&'static str> {
    if config_value(release, "ID") != "ubuntu" {
        return None;
    }
    match config_value(release, "VERSION_CODENAME") {
        "jammy" => Some("jammy"),
        "noble" => Some("noble"),
        "resolute" => Some("resolute"),
        _ => None,
    }
}

// Refresh configured sources first so that an empty or stale cache doesn't add
// a third-party source when the system already has a usable package.
const INSTALL_UBUNTU: &str = r#"
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C
umask 022
has_candidate() {
    apt-cache policy waydroid | awk '$1 == "Candidate:" && $2 != "(none)" { found=1 } END { exit !found }'
}
apt-get -o APT::Update::Error-Mode=any update
if ! has_candidate; then
    source=/etc/apt/sources.list.d/kawarawm-waydroid.sources
    temp=$(mktemp /etc/apt/sources.list.d/.kawarawm-waydroid.XXXXXXXX)
    cleanup() {
        rm -f -- "$temp"
        if [ -n "${uncommitted:-}" ]; then rm -f -- "$source"; fi
    }
    trap cleanup EXIT
    {
        printf 'Types: deb\nURIs: https://repo.waydro.id/\nSuites: %s\nComponents: main\nSigned-By:\n' "$1"
        printf '%s\n' "$2" | sed -e 's/^$/./' -e 's/^/ /'
    } > "$temp"
    chmod 0644 "$temp"
    if [ -e "$source" ]; then
        cmp -s "$temp" "$source" || { echo "KawaraWM's Waydroid APT source has been modified." >&2; exit 1; }
    else
        for entry in /etc/apt/sources.list /etc/apt/sources.list.d/*.list /etc/apt/sources.list.d/*.sources; do
            if [ -f "$entry" ] && grep -Eq '^[[:space:]]*(deb[[:space:]]|URIs:[[:space:]]).*https?://repo\.waydro\.id([/[:space:]]|$)' "$entry"; then
                echo "An existing Waydroid APT source has no installation candidate; check its configuration." >&2
                exit 1
            fi
        done
        ln -- "$temp" "$source"
        uncommitted=yes
    fi
    apt-get -o APT::Update::Error-Mode=any \
        -o APT::Get::List-Cleanup=0 -o Dir::Etc::sourcelist="$source" -o Dir::Etc::sourceparts=- update
    if ! has_candidate; then
        echo "The Waydroid repository has no package for this Ubuntu release and architecture." >&2
        exit 1
    fi
    unset uncommitted
fi
apt-get --assume-yes install waydroid
"#;

fn root_script(script: &str, args: &[&str]) -> Result<(), String> {
    root_script_output(script, args).map(|_| ())
}

fn root_script_output(script: &str, args: &[&str]) -> Result<Output, String> {
    let mut command = vec![
        "/usr/bin/bash",
        "--noprofile",
        "--norc",
        "-ec",
        script,
        "kawarawm",
    ];
    command.extend_from_slice(args);
    privileged_output(&command)
}

pub(super) fn install_ubuntu(suite: &str) -> Result<(), String> {
    // https://repo.waydro.id/waydroid.gpg
    // 7CE0 331F 71E0 A238 BB10 02D7 0E40 6D18 1DCE E19C
    let key = include_str!("../data/waydroid-archive-keyring.asc").trim_end();
    root_script(INSTALL_UBUNTU, &[suite, key])
}

fn android_language(locale: &str) -> Option<String> {
    let mut parts = locale.split(['_', '-']);
    let language = parts.next()?;
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    match parts.next() {
        None if language == "ja" => Some("ja-JP".into()),
        None => Some(language.into()),
        Some(region)
            if region.len() == 2
                && region.bytes().all(|c| c.is_ascii_uppercase())
                && parts.next().is_none() =>
        {
            Some(format!("{language}-{region}"))
        }
        _ => None,
    }
}

pub(super) fn linux_language() -> Option<String> {
    locale::requested()
        .iter()
        .find_map(|locale| android_language(locale))
}

pub(super) fn initialize(image: Image, language: Option<&str>) -> Result<Option<String>, String> {
    let Some(language) = language else {
        elevate(&[WAYDROID, "init", "-s", image.system_type()])?;
        return Ok(None);
    };
    // Waydroid copies these boot properties into the image. Android's own
    // persisted locale takes precedence once the user chooses a language.
    let output = root_script_output(
        r#"
/usr/bin/waydroid init -s "$1"
file=/var/lib/waydroid/waydroid_base.prop
if [ ! -f "$file" ] || [ -L "$file" ]; then
    echo kawarawm:language_error
elif ! /usr/bin/grep -q '^persist\.sys\.locale=' "$file"; then
    printf '\npersist.sys.locale=%s\n' "$2" >> "$file" || echo kawarawm:language_error
fi
"#,
        &[image.system_type(), language],
    )?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line == "kawarawm:language_error")
        .then(|| tr("Waydroid could not save its initial language.").into()))
}

const ANDROID_PROBE: &str = r#"
if [ "$(/system/bin/getprop sys.boot_completed)" = 1 ]; then
    printf 'kawarawm:locale=%s\n' "$(/system/bin/getprop persist.sys.locale)"
fi
if ! /system/bin/ip -o -4 addr show scope global | /system/bin/grep -q 'inet '; then
    echo kawarawm:no_address
    exit
fi
if [ ! -x /system/bin/curl ]; then
    echo kawarawm:unknown
    exit
fi
code=$(/system/bin/curl -q -4 --silent --max-time 8 --write-out '%{http_code}' --output /dev/null "$1")
case "$?:$code" in
    0:204) echo kawarawm:online ;;
    6:*) echo kawarawm:dns ;;
    7:*|28:*) echo kawarawm:transport ;;
    *) echo kawarawm:https ;;
esac
"#;

fn guest_probe(output: &str) -> (Network, bool) {
    match output
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("kawarawm:"))
    {
        Some("online") => (Network::Online, false),
        Some("no_address") => (Network::NoAddress, true),
        Some("dns") => (Network::Dns, true),
        Some("transport") => (Network::Https, true),
        Some("https") => (Network::Https, false),
        _ => (Network::Unknown, false),
    }
}

const HOST_PROBE: &str = r#"
import sys
import urllib.request
try:
    with urllib.request.urlopen(sys.argv[1], timeout=6) as response:
        sys.exit(0 if response.status == 204 and response.geturl() == sys.argv[1] else 1)
except (OSError, ValueError):
    sys.exit(1)
"#;

impl Host {
    fn active_firewall(&self) -> Option<Firewall> {
        if self.bridge.is_some() || self.bazzite || !Path::new("/sys/class/net/waydroid0").is_dir()
        {
            return None;
        }
        let ufw = Path::new("/usr/sbin/ufw").is_file()
            && fs::read_to_string("/etc/ufw/ufw.conf")
                .is_ok_and(|config| config_value(&config, "ENABLED") == "yes");
        let firewalld = Path::new("/usr/bin/firewall-cmd").is_file()
            && self
                .command("/usr/bin/firewall-cmd", true)
                .arg("--state")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
        match (ufw, firewalld) {
            (true, false) => Some(Firewall::Ufw),
            (false, true) => Some(Firewall::Firewalld),
            _ => None,
        }
    }

    pub(super) fn check_network(
        &self,
        mut status: Status,
        expected_language: Option<&str>,
    ) -> Result<Status, String> {
        if status.elsewhere || !status.can_check_network {
            return Err(tr("Check the connection on the desktop running Waydroid.").into());
        }
        if !status.here {
            status.network = Some(Network::AndroidNotRunning);
            return Ok(status);
        }
        let output = privileged_output(&[
            "/usr/bin/timeout",
            "--kill-after=2s",
            "15s",
            WAYDROID,
            "--details-to-stdout",
            "shell",
            "--",
            "/system/bin/sh",
            "-c",
            ANDROID_PROBE,
            "kawarawm",
            CONNECTIVITY_URL,
        ])?;
        Ok(self.network_result(status, &output, expected_language))
    }

    fn network_result(
        &self,
        mut status: Status,
        output: &Output,
        expected_language: Option<&str>,
    ) -> Status {
        let text = String::from_utf8_lossy(&output.stdout);
        let (network, firewall_may_help) = guest_probe(&text);
        if let Some(expected) = expected_language {
            if text
                .lines()
                .find_map(|line| line.strip_prefix("kawarawm:locale="))
                .is_some_and(|actual| actual != expected)
            {
                status.language_error =
                    Some(tr("Android did not start in the selected language.").into());
            }
        }
        status.network = Some(network);
        if matches!(network, Network::NoAddress | Network::Dns | Network::Https) {
            let host_online = self
                .command("/usr/bin/python3", true)
                .args(["-c", HOST_PROBE, CONNECTIVITY_URL])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if host_online && firewall_may_help {
                status.firewall = self.active_firewall();
            } else if !host_online {
                status.network = Some(Network::HostUnreachable);
            }
        }
        status
    }

    pub(super) fn first_boot(&self, mut status: Status, expected_language: Option<&str>) -> Status {
        if !status.here {
            let Ok(mut child) = self
                .command(WAYDROID, false)
                .args(["--details-to-stdout", "session", "start"])
                .spawn()
            else {
                status.network = Some(Network::AndroidNotRunning);
                return status;
            };
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while status.ip.is_none() && !status.elsewhere && Instant::now() < deadline {
            thread::sleep(Duration::from_secs(1));
            if let Ok(current) = self.status() {
                status = current;
            }
        }
        self.check_network(status.clone(), expected_language)
            .unwrap_or_else(|_| {
                status.network = Some(Network::Unknown);
                status
            })
    }

    pub(super) fn repair_network(
        &self,
        status: Status,
        firewall: Firewall,
    ) -> Result<Status, String> {
        if !status.here || self.active_firewall() != Some(firewall) {
            return Err(
                tr("The firewall or Waydroid session changed. Check connectivity again.").into(),
            );
        }
        let rules = match firewall {
            Firewall::Ufw => REPAIR_UFW,
            Firewall::Firewalld => REPAIR_FIREWALLD,
        };
        let command = format!(
            r#"{rules}
sleep 2
exec /usr/bin/timeout --kill-after=2s 15s /usr/bin/waydroid --details-to-stdout shell -- /system/bin/sh -c "$1" kawarawm "$2"
"#
        );
        let output = root_script_output(&command, &[ANDROID_PROBE, CONNECTIVITY_URL])?;
        Ok(self.network_result(self.status()?, &output, None))
    }
}

const REPAIR_UFW: &str = r#"
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C
ufw status | grep -qx 'Status: active'
uplink=$(ip -4 route get 1.1.1.1 | awk 'NR == 1 { for (i=1; i<NF; i++) if ($i == "dev") { print $(i+1); exit } }')
subnet=$(ip -o -4 route show dev waydroid0 proto kernel scope link | awk 'NR == 1 { print $1 }')
bridge=$(ip -o -4 address show dev waydroid0 scope global | awk 'NR == 1 { split($4, a, "/"); print a[1] }')
if [ -z "$uplink" ] || [ "$uplink" = waydroid0 ] || [ "$uplink" = lo ] || [ -z "$subnet" ] || [ -z "$bridge" ]; then
    echo "Could not identify the Waydroid bridge and IPv4 uplink." >&2
    exit 1
fi
ufw allow in on waydroid0 proto udp from 0.0.0.0/0 to 255.255.255.255 port 67
ufw allow in on waydroid0 proto udp from "$subnet" to "$bridge" port 67
ufw allow in on waydroid0 proto udp from "$subnet" to "$bridge" port 53
ufw allow in on waydroid0 proto tcp from "$subnet" to "$bridge" port 53
ufw route allow in on waydroid0 out on "$uplink" from "$subnet" to 0.0.0.0/0
"#;

const REPAIR_FIREWALLD: &str = r#"
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C
zone=kawara-waydroid
policy=kawara-wd-egress
firewall-cmd --state
for scope in runtime permanent; do
    args=()
    if [ "$scope" = permanent ]; then args+=(--permanent); fi
    current=$(firewall-cmd "${args[@]}" --get-zone-of-interface=waydroid0) || {
        [ "$current" = 'no zone' ] || exit 1
    }
    if [ "$current" != 'no zone' ] && [ "$current" != "$zone" ]; then
        echo "waydroid0 already belongs to firewalld zone $current." >&2
        exit 1
    fi
done
fw() { firewall-cmd --permanent "$@"; }
if ! fw --get-zones | tr ' ' '\n' | grep -Fxq "$zone"; then
    fw --new-zone="$zone"
fi
interfaces=$(fw --zone="$zone" --list-interfaces)
sources=$(fw --zone="$zone" --list-sources)
if { [ -n "$interfaces" ] && [ "$interfaces" != waydroid0 ]; } || [ -n "$sources" ]; then
    echo "The KawaraWM firewalld zone already has other members." >&2
    exit 1
fi
fw --zone="$zone" --add-service=dhcp
fw --zone="$zone" --add-service=dns
if ! fw --get-policies | tr ' ' '\n' | grep -Fxq "$policy"; then
    fw --new-policy="$policy"
fi
ingress=$(fw --policy="$policy" --list-ingress-zones)
egress=$(fw --policy="$policy" --list-egress-zones)
if { [ -n "$ingress" ] && [ "$ingress" != "$zone" ]; } || { [ -n "$egress" ] && [ "$egress" != ANY ]; }; then
    echo "The KawaraWM firewalld policy already has other zones." >&2
    exit 1
fi
fw --policy="$policy" --add-ingress-zone="$zone"
fw --policy="$policy" --add-egress-zone=ANY
fw --policy="$policy" --add-rich-rule='rule family="ipv4" accept'
fw --zone="$zone" --add-interface=waydroid0
firewall-cmd --reload
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_language_is_a_valid_android_locale() {
        assert_eq!(android_language("ja_JP").as_deref(), Some("ja-JP"));
        assert_eq!(android_language("ja").as_deref(), Some("ja-JP"));
        assert_eq!(android_language("fr_CA").as_deref(), Some("fr-CA"));
        assert!(android_language("C").is_none());
        assert!(android_language("ja_JP\nenable=true").is_none());
    }

    #[test]
    fn only_supported_native_ubuntu_suites_can_add_a_source() {
        assert_eq!(
            ubuntu_suite("ID=ubuntu\nVERSION_CODENAME=noble"),
            Some("noble")
        );
        assert_eq!(
            ubuntu_suite("ID=ubuntu\nVERSION_CODENAME=resolute"),
            Some("resolute")
        );
        assert_eq!(ubuntu_suite("ID=linuxmint\nVERSION_CODENAME=noble"), None);
        assert_eq!(ubuntu_suite("ID=ubuntu\nVERSION_CODENAME=unknown"), None);
    }

    #[test]
    fn android_shell_success_alone_does_not_mean_https_works() {
        assert_eq!(guest_probe("some other output"), (Network::Unknown, false));
        assert_eq!(guest_probe("log\nkawarawm:dns\n"), (Network::Dns, true));
        assert_eq!(guest_probe("kawarawm:https\n"), (Network::Https, false));
        assert_eq!(guest_probe("kawarawm:online\n"), (Network::Online, false));
    }
}
