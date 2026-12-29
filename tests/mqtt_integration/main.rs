// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests for MQTT devices, run against an in-process fake broker.

#![cfg(feature = "mqtt")]

mod connection;
mod detached;
mod detection;
mod discovery;
mod energy;
mod events;
mod fake_broker;
mod ownership;
mod state_query;

use std::sync::mpsc;
use std::time::Duration;

use fake_broker::FakeBroker;
use tasmor_lib::protocol::SharedMqttClient;
use tasmor_lib::state::DeviceState;
use tasmor_lib::subscription::Subscribable;
use tasmor_lib::{CapabilitiesBuilder, Device, Error, MqttBroker, PowerState};

const TOPIC: &str = "lamp";
/// Long enough for a loaded CI machine; only reached when a test fails.
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

type FollowedLight = Device<SharedMqttClient>;

async fn connect(fake: &FakeBroker) -> MqttBroker {
    connect_with_capacity(fake, 1024).await
}

async fn connect_with_capacity(fake: &FakeBroker, event_capacity: usize) -> MqttBroker {
    MqttBroker::builder()
        .host("127.0.0.1")
        .port(fake.port())
        .command_timeout(Duration::from_millis(500))
        .event_channel_capacity(event_capacity)
        .build()
        .await
        .unwrap()
}

async fn follow(broker: &MqttBroker) -> Result<(FollowedLight, DeviceState), Error> {
    let capabilities = CapabilitiesBuilder::new().with_dimmer_control().build();
    broker
        .device(TOPIC)
        .with_capabilities(capabilities)
        .build_without_probe()
        .await
}

/// Waits until a condition holds. Returns whether it did.
async fn eventually(condition: impl Fn() -> bool) -> bool {
    let polling = async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(EVENT_TIMEOUT, polling).await.is_ok()
}

/// Checks that a device still receives events and answers commands.
async fn assert_working(fake: &FakeBroker, device: &FollowedLight) {
    let (tx, rx) = mpsc::channel();
    let id = device.on_power_changed(move |_, state| {
        let _ = tx.send(state);
    });
    // The light only ever answers "ON", so "OFF" can only be this message.
    fake.publish(&format!("tele/{TOPIC}/STATE"), r#"{"POWER":"OFF"}"#);
    let received = std::iter::from_fn(|| rx.recv_timeout(EVENT_TIMEOUT).ok())
        .any(|state| state == PowerState::Off);
    assert!(received, "the device no longer receives events");
    device.unsubscribe(id);

    let power = device.get_power().await;
    assert!(power.is_ok(), "the device no longer answers: {power:?}");
}
