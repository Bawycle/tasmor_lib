// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Events and commands of a device that is being followed.

use std::sync::mpsc;

use tasmor_lib::PowerState;
use tasmor_lib::subscription::Subscribable;

use crate::fake_broker::{FakeBroker, Light};
use crate::{EVENT_TIMEOUT, TOPIC, connect, follow};

#[tokio::test(flavor = "multi_thread")]
async fn on_connected_reports_fresh_state_when_device_returns() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let (device, _) = follow(&connect(&fake).await).await.unwrap();
    let (tx, rx) = mpsc::channel();
    let offline_tx = tx.clone();
    device.on_disconnected(move || offline_tx.send(None).unwrap());
    device.on_connected(move |state| tx.send(Some(state.clone())).unwrap());

    fake.publish(&format!("tele/{TOPIC}/LWT"), "Offline");
    assert!(rx.recv_timeout(EVENT_TIMEOUT).unwrap().is_none());

    fake.publish(&format!("tele/{TOPIC}/LWT"), "Online");
    let state = rx
        .recv_timeout(EVENT_TIMEOUT)
        .expect("on_connected should be called")
        .expect("the event should be a connection");
    assert_eq!(state.power(1), Some(PowerState::On));
    assert_eq!(state.dimmer().map(|d| d.value()), Some(42));
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_commands_receive_their_own_responses() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new().slow("Dimmer"));
    let (device, _) = follow(&connect(&fake).await).await.unwrap();

    let (dimmer, power) = tokio::join!(device.get_dimmer(), device.get_power());

    assert_eq!(dimmer.expect("dimmer response").dimmer(), 42);
    assert_eq!(
        power.expect("power response").first_power_state().unwrap(),
        PowerState::On
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unread_results_do_not_block_the_event_loop() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let (device, _) = follow(&connect(&fake).await).await.unwrap();
    let (tx, rx) = mpsc::channel();
    device.on_disconnected(move || tx.send(()).unwrap());

    // Results of actions the application did not request, such as button
    // presses. Well above the capacity of the response channel.
    for _ in 0..50 {
        fake.publish(&format!("stat/{TOPIC}/RESULT"), r#"{"POWER":"OFF"}"#);
    }
    fake.publish(&format!("tele/{TOPIC}/LWT"), "Offline");

    rx.recv_timeout(EVENT_TIMEOUT)
        .expect("later events should still be delivered");
    // The unread results must not be mistaken for the answer to a new command.
    let power = device.get_power().await.expect("power response");
    assert_eq!(power.first_power_state().unwrap(), PowerState::On);
}
