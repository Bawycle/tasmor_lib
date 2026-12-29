// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests for MQTT devices, run against an in-process fake broker.

#![cfg(feature = "mqtt")]

mod connection;
mod events;
mod fake_broker;
mod state_query;

use std::time::Duration;

use fake_broker::FakeBroker;
use tasmor_lib::protocol::SharedMqttClient;
use tasmor_lib::state::DeviceState;
use tasmor_lib::{CapabilitiesBuilder, Device, Error, MqttBroker};

const TOPIC: &str = "lamp";
/// Long enough for a loaded CI machine; only reached when a test fails.
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

type FollowedLight = Device<SharedMqttClient>;

async fn connect(fake: &FakeBroker) -> MqttBroker {
    MqttBroker::builder()
        .host("127.0.0.1")
        .port(fake.port())
        .command_timeout(Duration::from_millis(500))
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
