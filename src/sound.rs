//! Audio outputs, read from PipeWire's object graph (`pw-dump`).
//!
//! A sound card can have several outputs while only one of its profiles is
//! active. An NVIDIA HDMI controller, for instance, has one profile per
//! connector, so only one of its HDMI sinks exists at a time. Listing the
//! card's routes instead of its sinks shows every connected output; choosing
//! one switches the card's profile first and then makes its sink the default.

use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A sink that belongs to no card route, such as a virtual sink.
    Node(u32),
    /// An output of a card. `profile` is set when the card has to switch to it.
    Route {
        device: u32,
        route: u32,
        profile: Option<u32>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Output {
    pub label: String,
    pub selected: bool,
    pub target: Target,
}

/// Where a chosen route stands while the card switches to it.
#[derive(Debug, PartialEq, Eq)]
pub enum RouteState {
    /// The route is active and this sink plays through it.
    Ready(u32),
    /// The card's sink exists but plays through another route of this profile device.
    Inactive { card_device: u32 },
    /// The sink is not there yet.
    Missing,
}

struct Sink {
    id: u32,
    name: String,
    description: String,
    device: Option<u32>,
    card_device: Option<u32>,
}

struct Route<'a> {
    index: u32,
    description: &'a str,
    product: Option<&'a str>,
    available: &'a str,
    profiles: Vec<u32>,
    devices: Vec<u32>,
}

fn number(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => number.as_u64()?.try_into().ok(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn numbers(value: &Value) -> Vec<u32> {
    value.as_array().map_or_else(Vec::new, |values| {
        values.iter().filter_map(number).collect()
    })
}

fn objects(dump: &str) -> Result<Vec<Value>, String> {
    serde_json::from_str(dump).map_err(|error| format!("pw-dump: {error}"))
}

fn is(object: &Value, kind: &str) -> bool {
    object["type"].as_str() == Some(kind)
}

fn props(object: &Value) -> &Value {
    &object["info"]["props"]
}

fn params<'a>(object: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    object["info"]["params"][name]
        .as_array()
        .into_iter()
        .flatten()
}

fn sinks(objects: &[Value]) -> Vec<Sink> {
    objects
        .iter()
        .filter(|object| {
            is(object, "PipeWire:Interface:Node")
                && props(object)["media.class"].as_str() == Some("Audio/Sink")
        })
        .filter_map(|object| {
            let props = props(object);
            let name = props["node.name"].as_str()?.to_owned();
            Some(Sink {
                id: number(&object["id"])?,
                description: props["node.description"]
                    .as_str()
                    .unwrap_or(&name)
                    .to_owned(),
                name,
                device: number(&props["device.id"]),
                card_device: number(&props["card.profile.device"]),
            })
        })
        .collect()
}

/// The name of the sink WirePlumber currently plays to by default.
fn default_sink(objects: &[Value]) -> Option<String> {
    let metadata = objects.iter().find(|object| {
        is(object, "PipeWire:Interface:Metadata")
            && object["props"]["metadata.name"].as_str() == Some("default")
    })?;
    let value = &metadata["metadata"]
        .as_array()?
        .iter()
        .find(|entry| entry["key"].as_str() == Some("default.audio.sink"))?["value"];
    match value {
        Value::String(text) => serde_json::from_str::<Value>(text).ok()?["name"]
            .as_str()
            .map(str::to_owned),
        _ => value["name"].as_str().map(str::to_owned),
    }
}

fn audio_devices(objects: &[Value]) -> impl Iterator<Item = (u32, &Value)> {
    objects.iter().filter_map(|object| {
        (is(object, "PipeWire:Interface:Device")
            && props(object)["media.class"].as_str() == Some("Audio/Device"))
        .then(|| Some((number(&object["id"])?, object)))
        .flatten()
    })
}

fn output_routes(device: &Value) -> Vec<Route<'_>> {
    params(device, "EnumRoute")
        .filter(|route| route["direction"].as_str() == Some("Output"))
        .filter_map(|route| {
            // `info` is a count followed by alternating keys and values.
            let info = route["info"].as_array();
            let product = info.and_then(|info| {
                info.iter()
                    .position(|item| item.as_str() == Some("device.product.name"))
                    .and_then(|key| info.get(key + 1)?.as_str())
                    .filter(|name| !name.is_empty())
            });
            Some(Route {
                index: number(&route["index"])?,
                description: route["description"].as_str()?,
                product,
                available: route["available"].as_str().unwrap_or("unknown"),
                profiles: numbers(&route["profiles"]),
                devices: numbers(&route["devices"]),
            })
        })
        .collect()
}

/// The active output routes of a card, each with the profile device it plays through.
fn active_routes(device: &Value) -> Vec<(u32, u32)> {
    params(device, "Route")
        .filter(|route| route["direction"].as_str() == Some("Output"))
        .filter_map(|route| Some((number(&route["index"])?, number(&route["device"])?)))
        .collect()
}

/// The profile to switch to for `route`, or `None` when the active one already has it.
fn profile_for(device: &Value, route: &Route) -> Result<Option<u32>, ()> {
    let active = params(device, "Profile").find_map(|profile| number(&profile["index"]));
    if active.is_some_and(|active| route.profiles.contains(&active)) {
        return Ok(None);
    }
    params(device, "EnumProfile")
        .filter_map(|profile| {
            let index = number(&profile["index"])?;
            route.profiles.contains(&index).then(|| {
                let available = profile["available"].as_str() != Some("no");
                let priority = profile["priority"].as_i64().unwrap_or(0);
                ((available, priority), index)
            })
        })
        .max()
        .map(|(_, index)| Some(index))
        .ok_or(())
}

/// Every output a user can pick: the connected outputs of each card, whether or not
/// its active profile includes them, then the sinks that belong to no card route.
pub fn outputs(dump: &str) -> Result<Vec<Output>, String> {
    let objects = objects(dump)?;
    let sinks = sinks(&objects);
    let default =
        default_sink(&objects).and_then(|name| sinks.iter().find(|sink| sink.name == name));
    let mut outputs = Vec::new();
    let mut routed = HashSet::new();
    for (id, device) in audio_devices(&objects) {
        let routes = output_routes(device);
        if routes.is_empty() {
            continue;
        }
        routed.insert(id);
        let active = active_routes(device);
        let props = props(device);
        let card = props["device.nick"]
            .as_str()
            .or(props["device.description"].as_str())
            .unwrap_or("");
        for route in &routes {
            let playing = active
                .iter()
                .find(|(index, _)| *index == route.index)
                .map(|&(_, card_device)| card_device);
            // Ports without jack detection report "unknown"; list those only while in use.
            if route.available == "no" || (route.available != "yes" && playing.is_none()) {
                continue;
            }
            let Ok(profile) = profile_for(device, route) else {
                continue;
            };
            let name = route.product.unwrap_or(card);
            outputs.push(Output {
                label: if name.is_empty() {
                    route.description.to_owned()
                } else {
                    format!("{} · {name}", route.description)
                },
                selected: playing.is_some()
                    && default
                        .is_some_and(|sink| sink.device == Some(id) && sink.card_device == playing),
                target: Target::Route {
                    device: id,
                    route: route.index,
                    profile,
                },
            });
        }
    }
    outputs.extend(
        sinks
            .iter()
            .filter(|sink| !sink.device.is_some_and(|device| routed.contains(&device)))
            .map(|sink| Output {
                label: sink.description.clone(),
                selected: default.is_some_and(|default| default.id == sink.id),
                target: Target::Node(sink.id),
            }),
    );
    Ok(outputs)
}

/// How far a card has got in switching to `route`.
pub fn route_state(dump: &str, device: u32, route: u32) -> Result<RouteState, String> {
    let objects = objects(dump)?;
    let Some((_, card)) = audio_devices(&objects).find(|(id, _)| *id == device) else {
        return Ok(RouteState::Missing);
    };
    let sinks = sinks(&objects);
    let sink_on = |card_device: u32| {
        sinks
            .iter()
            .find(|sink| sink.device == Some(device) && sink.card_device == Some(card_device))
    };
    if let Some(&(_, card_device)) = active_routes(card)
        .iter()
        .find(|(index, _)| *index == route)
    {
        return Ok(
            sink_on(card_device).map_or(RouteState::Missing, |sink| RouteState::Ready(sink.id))
        );
    }
    let devices = output_routes(card)
        .into_iter()
        .find(|candidate| candidate.index == route)
        .map(|route| route.devices)
        .unwrap_or_default();
    Ok(devices
        .into_iter()
        .find(|&card_device| sink_on(card_device).is_some())
        .map_or(RouteState::Missing, |card_device| RouteState::Inactive {
            card_device,
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from a machine with a USB headset and an NVIDIA card driving two monitors.
    const DUMP: &str = r#"[
      {"id": 38, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"},
       "metadata": [{"subject": 0, "key": "default.audio.sink", "type": "Spa:String:JSON",
                     "value": {"name": "alsa_output.hdmi-stereo-extra1"}}]},
      {"id": 58, "type": "PipeWire:Interface:Device", "info": {
        "props": {"media.class": "Audio/Device", "device.nick": "C-Media(R) Audio"},
        "params": {
          "EnumProfile": [{"index": 1, "priority": 6565, "available": "unknown"}],
          "Profile": [{"index": 1}],
          "EnumRoute": [
            {"index": 0, "direction": "Input", "description": "Microphone", "available": "unknown",
             "profiles": [1], "devices": [0]},
            {"index": 2, "direction": "Output", "description": "Analog Output", "available": "unknown",
             "info": [2, "port.type", "analog", "card.profile.port", "2"], "profiles": [3, 1, 2], "devices": [4]},
            {"index": 3, "direction": "Output", "description": "Digital Output (S/PDIF)", "available": "unknown",
             "profiles": [6, 4, 5], "devices": [5]}],
          "Route": [{"index": 0, "direction": "Input", "device": 0},
                    {"index": 2, "direction": "Output", "device": 4}]}}},
      {"id": 59, "type": "PipeWire:Interface:Device", "info": {
        "props": {"media.class": "Audio/Device", "device.nick": "HDA NVidia"},
        "params": {
          "EnumProfile": [{"index": 0, "priority": 0, "available": "yes"},
                          {"index": 1, "priority": 5900, "available": "yes"},
                          {"index": 2, "priority": 5700, "available": "yes"},
                          {"index": 3, "priority": 5700, "available": "no"}],
          "Profile": [{"index": 2}],
          "EnumRoute": [
            {"index": 0, "direction": "Output", "description": "HDMI / DisplayPort", "available": "yes",
             "info": [2, "device.product.name", "N2F", "port.type", "hdmi"], "profiles": [1], "devices": [4]},
            {"index": 1, "direction": "Output", "description": "HDMI / DisplayPort 2", "available": "yes",
             "info": [2, "device.product.name", "M237WS", "port.type", "hdmi"], "profiles": [2], "devices": [5]},
            {"index": 2, "direction": "Output", "description": "HDMI / DisplayPort 3", "available": "no",
             "profiles": [3], "devices": [6]}],
          "Route": [{"index": 1, "direction": "Output", "device": 5}]}}},
      {"id": 43, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Audio/Sink", "node.name": "alsa_output.analog-stereo",
        "node.description": "C-Media(R) Audio Analog Stereo", "device.id": 58, "card.profile.device": 4}}},
      {"id": 57, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Audio/Sink", "node.name": "alsa_output.hdmi-stereo-extra1",
        "node.description": "GA106 Digital Stereo (HDMI 2)", "device.id": 59, "card.profile.device": 5}}},
      {"id": 90, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Audio/Sink", "node.name": "effects", "node.description": "Easy Effects Sink"}}}
    ]"#;

    #[test]
    fn lists_outputs_of_inactive_profiles_and_virtual_sinks() {
        let outputs = outputs(DUMP).unwrap();
        assert_eq!(
            outputs,
            [
                Output {
                    label: "Analog Output · C-Media(R) Audio".into(),
                    selected: false,
                    target: Target::Route {
                        device: 58,
                        route: 2,
                        profile: None
                    },
                },
                Output {
                    label: "HDMI / DisplayPort · N2F".into(),
                    selected: false,
                    target: Target::Route {
                        device: 59,
                        route: 0,
                        profile: Some(1)
                    },
                },
                Output {
                    label: "HDMI / DisplayPort 2 · M237WS".into(),
                    selected: true,
                    target: Target::Route {
                        device: 59,
                        route: 1,
                        profile: None
                    },
                },
                Output {
                    label: "Easy Effects Sink".into(),
                    selected: false,
                    target: Target::Node(90),
                },
            ]
        );
    }

    #[test]
    fn follows_a_route_until_its_sink_plays() {
        assert_eq!(route_state(DUMP, 59, 1), Ok(RouteState::Ready(57)));
        assert_eq!(route_state(DUMP, 59, 0), Ok(RouteState::Missing));
        assert_eq!(route_state(DUMP, 58, 3), Ok(RouteState::Missing));
        let switched = DUMP.replace(
            r#""Route": [{"index": 1, "direction": "Output", "device": 5}]"#,
            r#""Route": []"#,
        );
        assert_eq!(
            route_state(&switched, 59, 1),
            Ok(RouteState::Inactive { card_device: 5 })
        );
    }
}
