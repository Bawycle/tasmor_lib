// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measurements of a device with several meters.

use std::sync::mpsc;

use tasmor_lib::subscription::Subscribable;

use crate::fake_broker::{FakeBroker, Light};
use crate::{EVENT_TIMEOUT, TOPIC, connect};

const TWO_METERS: &str = r#"{"ENERGY":{"Total":1.5,"Power":[12,30]}}"#;

fn power_strip() -> Light {
    Light::new().with_status("10", &format!(r#"{{"StatusSNS":{TWO_METERS}}}"#))
}

#[tokio::test(flavor = "multi_thread")]
async fn state_has_the_whole_device() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, power_strip());

    let (_device, state) = connect(&fake).await.device(TOPIC).build().await.unwrap();

    assert_eq!(state.energy_total(), Some(1.5));
    assert_eq!(state.power_consumption(), Some(42.0));
}

#[tokio::test(flavor = "multi_thread")]
async fn telemetry_has_the_whole_device() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, power_strip());
    let (device, _) = connect(&fake).await.device(TOPIC).build().await.unwrap();
    let (tx, rx) = mpsc::channel();
    device.on_energy_changed(move |energy| {
        let _ = tx.send(energy);
    });

    fake.publish(&format!("tele/{TOPIC}/SENSOR"), TWO_METERS);

    let energy = rx.recv_timeout(EVENT_TIMEOUT).expect("no measurement");
    assert_eq!(energy.energy_total, Some(1.5));
    assert_eq!(energy.power, Some(42.0));
}
