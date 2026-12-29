// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Light mode of a real RGBCCT light.
//!
//! The messages were recorded by `tests/fixtures/light_mode/capture.py`.

use serde_json::Value;
use tasmor_lib::LightMode;
use tasmor_lib::state::{DeviceState, StateChange};
use tasmor_lib::telemetry::TelemetryState;

macro_rules! capture {
    ($name:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "fixtures/light_mode/",
            $name,
            ".json"
        )))
        .unwrap()
    };
}

fn parse(message: &Value) -> TelemetryState {
    serde_json::from_value(message.clone()).unwrap()
}

#[test]
fn state_messages_give_the_mode_in_use() {
    let cases = [
        ("color", capture!("color"), Some(LightMode::Color)),
        ("color off", capture!("color_off"), Some(LightMode::Color)),
        ("color at 0", capture!("color_dimmer_0"), None),
        ("white", capture!("white"), Some(LightMode::White)),
        ("white off", capture!("white_off"), Some(LightMode::White)),
        ("white at 0", capture!("white_dimmer_0"), None),
        ("both", capture!("color_and_white"), Some(LightMode::Both)),
    ];
    for (name, capture, expected) in cases {
        let state = parse(&capture["state"]);
        assert_eq!(state.light_mode(), expected, "{name}");
    }
}

#[test]
fn command_answers_give_the_mode_in_use() {
    let color = capture!("color");
    let white = capture!("white");

    let answer = |capture: &Value, command| parse(&capture["answers"][command]).light_mode();

    assert_eq!(answer(&color, "Power ON"), None);
    assert_eq!(
        answer(&color, "HSBColor 120,100,50"),
        Some(LightMode::Color)
    );
    assert_eq!(answer(&white, "Dimmer 50"), Some(LightMode::White));
}

#[test]
fn device_state_follows_the_light() {
    let mut state = DeviceState::new();
    let mut mode_after = |capture: Value| {
        for change in parse(&capture["state"]).to_state_changes() {
            state.apply(&change);
        }
        state.light_mode()
    };

    assert_eq!(mode_after(capture!("color")), Some(LightMode::Color));
    // At 0 the light does not tell its mode: the last one is kept.
    assert_eq!(
        mode_after(capture!("color_dimmer_0")),
        Some(LightMode::Color)
    );
    assert_eq!(mode_after(capture!("white")), Some(LightMode::White));
}

#[test]
fn mode_is_part_of_the_change_events() {
    let changes = parse(&capture!("white")["state"]).to_state_changes();

    let [StateChange::Batch(changes)] = changes.as_slice() else {
        panic!("unexpected changes: {changes:?}");
    };
    assert!(changes.contains(&StateChange::LightMode(LightMode::White)));
}
