// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Devices whose callbacks are registered before they are followed.

use std::sync::mpsc;
use std::time::Duration;

use tasmor_lib::error::DeviceError;
use tasmor_lib::subscription::Subscribable;
use tasmor_lib::{CapabilitiesBuilder, DetachedDevice, Error, MqttBroker, PowerState};

use crate::fake_broker::{FakeBroker, Light};
use crate::{EVENT_TIMEOUT, TOPIC, assert_working, connect, eventually, follow};

/// Longer than the time a device is given before its state is queried.
const QUIET_TIME: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq)]
enum Event {
    Connected(Option<PowerState>),
    Disconnected,
}

fn prepare(broker: &MqttBroker) -> (DetachedDevice, mpsc::Receiver<Event>) {
    let capabilities = CapabilitiesBuilder::new().with_dimmer_control().build();
    let detached = broker
        .device(TOPIC)
        .with_capabilities(capabilities)
        .build_detached();
    let (tx, rx) = mpsc::channel();
    let connected_tx = tx.clone();
    detached.on_connected(move |state| {
        connected_tx.send(Event::Connected(state.power(1))).unwrap();
    });
    detached.on_disconnected(move || tx.send(Event::Disconnected).unwrap());
    (detached, rx)
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_device_is_reported_without_being_contacted() {
    let fake = FakeBroker::start();
    fake.retain(&format!("tele/{TOPIC}/LWT"), "Offline");
    let broker = connect(&fake).await;
    let (detached, events) = prepare(&broker);

    // Less than a single command timeout.
    let attached = tokio::time::timeout(Duration::from_millis(400), detached.attach()).await;

    let _device = attached.expect("attach waited for the device").unwrap();
    assert_eq!(events.recv_timeout(EVENT_TIMEOUT), Ok(Event::Disconnected));
    assert!(events.recv_timeout(QUIET_TIME).is_err());
    assert!(fake.commands().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn reachable_device_is_reported_once_with_its_state() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    let (detached, events) = prepare(&broker);

    let device = detached.attach().await.unwrap();

    let connected = Event::Connected(Some(PowerState::On));
    assert_eq!(events.recv_timeout(EVENT_TIMEOUT), Ok(connected));
    assert!(events.recv_timeout(QUIET_TIME).is_err());
    assert_working(&fake, &device).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn topic_is_only_used_once_attached() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    let (first, _first_events) = prepare(&broker);
    let (second, _second_events) = prepare(&broker);
    assert_eq!(broker.subscription_count().await, 0);

    let device = first.attach().await.unwrap();
    let refused = second.attach().await.unwrap_err();
    assert!(matches!(
        refused,
        Error::Device(DeviceError::TopicInUse { .. })
    ));
    assert_working(&fake, &device).await;

    drop(device);
    assert!(follow(&broker).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn state_of_the_device_is_reported_again_after_the_broker_returns() {
    let fake = FakeBroker::start();
    let lwt = format!("tele/{TOPIC}/LWT");
    fake.retain(&lwt, "Offline");
    let broker = connect(&fake).await;
    let (detached, events) = prepare(&broker);
    let _device = detached.attach().await.unwrap();
    assert_eq!(events.recv_timeout(EVENT_TIMEOUT), Ok(Event::Disconnected));

    // One event for the loss of the broker, one for the retained message.
    fake.cut_connection();
    assert!(eventually(|| fake.accepted_connections() == 2).await);

    assert_eq!(events.recv_timeout(EVENT_TIMEOUT), Ok(Event::Disconnected));
    assert_eq!(events.recv_timeout(EVENT_TIMEOUT), Ok(Event::Disconnected));
}
