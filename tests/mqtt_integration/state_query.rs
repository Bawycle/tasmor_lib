// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Queries of the complete device state.

use tasmor_lib::error::ProtocolError;
use tasmor_lib::{Error, LightMode, PowerState};

use crate::fake_broker::{FakeBroker, Light};
use crate::{TOPIC, connect, follow};

#[tokio::test(flavor = "multi_thread")]
async fn one_refused_command_keeps_the_other_values() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new().without("Dimmer"));

    let (_device, state) = follow(&connect(&fake).await).await.unwrap();

    assert_eq!(state.power(1), Some(PowerState::On));
    assert_eq!(state.dimmer(), None);
    assert_eq!(state.fade_enabled(), Some(false));
}

#[tokio::test(flavor = "multi_thread")]
async fn silent_device_is_an_error_after_one_timeout() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let (device, _) = follow(&connect(&fake).await).await.unwrap();

    fake.silence(TOPIC);
    let sent = fake.commands().len();
    let error = device.query_state().await.unwrap_err();

    assert!(
        matches!(error, Error::Protocol(ProtocolError::Timeout(_))),
        "unexpected error: {error:?}"
    );
    assert_eq!(fake.commands().len() - sent, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_relay_is_part_of_the_state() {
    let fake = FakeBroker::start();
    let runtime_state = r#"{"POWER1":"ON","POWER2":"OFF","POWER3":"ON"}"#;
    fake.add_light(TOPIC, Light::new().with_runtime_state(runtime_state));

    let (_device, state) = follow(&connect(&fake).await).await.unwrap();

    let relays = [
        (1, PowerState::On),
        (2, PowerState::Off),
        (3, PowerState::On),
    ];
    assert_eq!(state.all_power_states(), relays);
}

#[tokio::test(flavor = "multi_thread")]
async fn light_mode_is_part_of_the_state() {
    let fake = FakeBroker::start();
    let runtime_state = r#"{"POWER":"ON","HSBColor":"0,100,0","White":42,"CT":300}"#;
    fake.add_light(TOPIC, Light::new().with_runtime_state(runtime_state));

    let (_device, state) = follow(&connect(&fake).await).await.unwrap();

    assert_eq!(state.light_mode(), Some(LightMode::White));
}

#[tokio::test(flavor = "multi_thread")]
async fn status_contains_the_sensors() {
    let fake = FakeBroker::start();
    let sensors = r#"{"StatusSNS":{"ENERGY":{"Power":5}}}"#;
    fake.add_light(TOPIC, Light::new().with_status("10", sensors));
    let (device, _) = follow(&connect(&fake).await).await.unwrap();

    let status = device.status().await.unwrap();

    let sensors = status.sensors.expect("the sensors are missing");
    assert_eq!(sensors["ENERGY"]["Power"], 5);
    assert!(status.sensor_status.is_some());
}
