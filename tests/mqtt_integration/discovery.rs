// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Discovery of devices, next to devices already followed.

use std::sync::mpsc;
use std::time::Duration;

use tasmor_lib::subscription::Subscribable;

use crate::fake_broker::{FakeBroker, Light};
use crate::{EVENT_TIMEOUT, TOPIC, assert_working, connect, eventually, follow};

const DISCOVERY_TIME: Duration = Duration::from_millis(300);
const WILDCARDS: [&str; 2] = ["tele/+/LWT", "tele/+/STATE"];

#[tokio::test(flavor = "multi_thread")]
async fn topics_are_found_without_sending_any_command() {
    let fake = FakeBroker::start();
    fake.add_light("on", Light::new());
    fake.retain("tele/off/LWT", "Offline");
    let broker = connect(&fake).await;

    let (found, ()) = tokio::join!(broker.discover_topics(DISCOVERY_TIME), async {
        assert!(eventually(|| WILDCARDS.iter().all(|filter| fake.has_filter(filter))).await);
        fake.publish("tele/periodic/STATE", "{}");
        fake.publish("tele/periodic/SENSOR", "{}");
        fake.publish("tele/on/STATE", "{}");
    });

    let found: Vec<_> = found
        .unwrap()
        .into_iter()
        .map(|found| (found.topic, found.online))
        .collect();
    let expected = [("off", Some(false)), ("on", Some(true)), ("periodic", None)];
    assert_eq!(
        found,
        expected.map(|(topic, online)| (topic.into(), online))
    );
    assert_eq!(broker.subscription_count().await, 0);
    assert!(fake.commands().is_empty());
    assert!(eventually(|| !WILDCARDS.iter().any(|filter| fake.has_filter(filter))).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn followed_device_is_not_affected() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    fake.add_light("new", Light::new());
    fake.retain("tele/off/LWT", "Offline");
    let broker = connect(&fake).await;
    let (device, _) = follow(&broker).await.unwrap();

    let (found, ()) = tokio::join!(
        broker.discover_devices(DISCOVERY_TIME),
        assert_working(&fake, &device)
    );

    let found = found.unwrap();
    let topics: Vec<_> = found.iter().map(|(device, _)| device.topic()).collect();
    assert_eq!(topics, ["new"]);
    assert_working(&fake, &device).await;
    drop(found);
    assert!(eventually(|| !fake.has_filter("tele/new/+")).await);
    assert_working(&fake, &device).await;
}

/// The broker sends the retained `Online` of every device to the discovery.
#[tokio::test(flavor = "multi_thread")]
async fn followed_device_is_not_reported_as_connected_again() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    let (device, _) = follow(&broker).await.unwrap();
    let (tx, rx) = mpsc::channel();
    device.on_connected(move |_| tx.send(()).unwrap());

    broker.discover_topics(DISCOVERY_TIME).await.unwrap();

    // Longer than the time a device is given before its state is queried.
    assert!(rx.recv_timeout(Duration::from_secs(1)).is_err());
    fake.publish(&format!("tele/{TOPIC}/LWT"), "Online");
    rx.recv_timeout(EVENT_TIMEOUT)
        .expect("a restart should still be reported");
}

#[tokio::test(flavor = "multi_thread")]
async fn abandoned_discovery_leaves_the_broker_usable() {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;

    let abandoned = broker.discover_topics(Duration::from_secs(60));
    let result = tokio::time::timeout(Duration::from_millis(100), abandoned).await;
    assert!(result.is_err());

    // Two at once, right after the cleanup has started.
    let (first, second) = tokio::join!(
        broker.discover_topics(DISCOVERY_TIME),
        broker.discover_topics(DISCOVERY_TIME)
    );
    assert_eq!(first.unwrap().len(), 1);
    assert_eq!(second.unwrap().len(), 1);
    assert!(eventually(|| !WILDCARDS.iter().any(|filter| fake.has_filter(filter))).await);
}
