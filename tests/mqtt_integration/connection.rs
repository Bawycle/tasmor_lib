// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Loss and return of the connection to the broker.

use std::sync::mpsc;
use std::time::Duration;

use tasmor_lib::subscription::Subscribable;

use crate::fake_broker::{FakeBroker, Light};
use crate::{
    EVENT_TIMEOUT, FollowedLight, TOPIC, assert_working, connect, connect_with_capacity,
    eventually, follow,
};

#[tokio::test(flavor = "multi_thread")]
async fn is_connected_follows_the_broker_without_any_device() {
    let fake = FakeBroker::start();
    let broker = connect(&fake).await;

    fake.cut_connection();

    assert!(eventually(|| !broker.is_connected()).await, "loss not seen");
    assert!(
        eventually(|| broker.is_connected()).await,
        "return not seen"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn observer_sees_loss_and_return_without_any_device() {
    let fake = FakeBroker::start();
    let broker = connect(&fake).await;
    let mut connection = broker.watch_connection();
    let first = *connection.borrow();
    assert!(first.is_connected());

    fake.cut_connection();

    let wait = |connected| {
        let mut connection = connection.clone();
        async move {
            let observed = connection.wait_for(|status| status.is_connected() == connected);
            let status = tokio::time::timeout(EVENT_TIMEOUT, observed).await;
            *status.expect("no change observed").unwrap()
        }
    };
    assert_eq!(wait(false).await.session(), first.session());
    assert_eq!(wait(true).await.session(), first.session() + 1);
    assert!(connection.borrow_and_update().is_connected());
}

#[tokio::test(flavor = "multi_thread")]
async fn loss_is_observable_before_devices_are_told() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    let (device, _) = follow(&broker).await.unwrap();
    let connection = broker.watch_connection();
    let (tx, rx) = mpsc::channel();
    device.on_disconnected(move || {
        let _ = tx.send(connection.borrow().is_connected());
    });

    fake.cut_connection();

    let connected = rx.recv_timeout(EVENT_TIMEOUT).expect("loss not reported");
    assert!(!connected, "the observer still sees the broker connected");
}

/// Blocks the event loop inside a callback until the returned sender is dropped.
fn block_event_loop(fake: &FakeBroker, device: &FollowedLight) -> mpsc::Sender<()> {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    device.on_power_changed(move |_, _| {
        let _ = entered_tx.send(());
        // Returns at once when the sender is dropped.
        let _ = release_rx.lock().unwrap().recv();
    });
    fake.publish(&format!("tele/{TOPIC}/STATE"), r#"{"POWER":"OFF"}"#);
    entered_rx.recv_timeout(EVENT_TIMEOUT).unwrap();
    release_tx
}

/// Cuts the connection and waits until the client has connected again.
async fn cut_and_reconnect(fake: &FakeBroker, observed: &tasmor_lib::MqttBroker) {
    let session = observed.watch_connection().borrow().session();
    fake.cut_connection();
    let connection = observed.watch_connection();
    assert!(
        eventually(|| connection.borrow().session() > session).await,
        "the client did not connect again"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connection_changes_survive_a_full_channel() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect_with_capacity(&fake, 1).await;
    let (device, _) = follow(&broker).await.unwrap();
    let (tx, rx) = mpsc::channel();
    let lost_tx = tx.clone();
    device.on_disconnected(move || lost_tx.send("lost").unwrap());
    device.on_reconnected(move || tx.send("back").unwrap());

    let release = block_event_loop(&fake, &device);
    for _ in 0..3 {
        fake.publish(&format!("tele/{TOPIC}/STATE"), r#"{"POWER":"OFF"}"#);
    }
    cut_and_reconnect(&fake, &broker).await;
    drop(release);

    assert_eq!(rx.recv_timeout(EVENT_TIMEOUT), Ok("lost"));
    assert_eq!(rx.recv_timeout(EVENT_TIMEOUT), Ok("back"));
    assert!(broker.is_connected());
    for filter in [format!("tele/{TOPIC}/+"), format!("stat/{TOPIC}/+")] {
        assert!(fake.has_filter(&filter), "{filter} is not subscribed");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_received_before_a_loss_are_not_handled_after_it() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    let (device, _) = follow(&broker).await.unwrap();
    let (tx, rx) = mpsc::channel();
    device.on_dimmer_changed(move |dimmer| {
        let _ = tx.send(dimmer.value());
    });
    let (back_tx, back_rx) = mpsc::channel();
    device.on_reconnected(move || back_tx.send(()).unwrap());

    let release = block_event_loop(&fake, &device);
    let state_topic = format!("tele/{TOPIC}/STATE");
    fake.publish(&state_topic, r#"{"Dimmer":1}"#);
    // Leave time for the message to be queued before the cut.
    tokio::time::sleep(Duration::from_millis(200)).await;
    cut_and_reconnect(&fake, &broker).await;
    drop(release);
    back_rx.recv_timeout(EVENT_TIMEOUT).unwrap();
    fake.publish(&state_topic, r#"{"Dimmer":2}"#);

    assert_eq!(rx.recv_timeout(EVENT_TIMEOUT), Ok(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn connection_is_closed_with_its_last_user() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    let (device, _) = follow(&broker).await.unwrap();

    drop(broker);
    assert_working(&fake, &device).await;
    drop(device);

    assert!(
        eventually(|| fake.open_connections() == 0).await,
        "the connection is still open"
    );
    assert_eq!(fake.accepted_connections(), 1);
}

/// The process id is not enough: it is often 1 for every program in a container.
#[tokio::test(flavor = "multi_thread")]
async fn client_identifier_is_random_and_kept_after_a_loss() {
    let fake = FakeBroker::start();
    let _broker = connect(&fake).await;

    fake.cut_connection();
    assert!(eventually(|| fake.client_ids().len() == 2).await);

    let ids = fake.client_ids();
    let random = ids[0].strip_prefix("tasmor_").unwrap();
    assert_eq!(random.len(), 16, "unexpected identifier: {}", ids[0]);
    assert!(random.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(ids[0], ids[1]);
}
