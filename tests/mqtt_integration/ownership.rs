// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A topic belongs to one device at a time.

use tasmor_lib::error::DeviceError;
use tasmor_lib::subscription::Subscribable;
use tasmor_lib::{Error, MqttBroker};

use crate::fake_broker::{FakeBroker, Light};
use crate::{TOPIC, assert_working, connect, eventually, follow};

async fn start() -> (FakeBroker, MqttBroker) {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, Light::new());
    let broker = connect(&fake).await;
    (fake, broker)
}

#[tokio::test(flavor = "multi_thread")]
async fn second_device_on_a_followed_topic_is_refused() {
    let (fake, broker) = start().await;
    let (first, _) = follow(&broker).await.unwrap();

    let refused = follow(&broker).await.unwrap_err();

    assert!(
        matches!(&refused, Error::Device(DeviceError::TopicInUse { topic }) if topic == TOPIC),
        "unexpected error: {refused:?}"
    );
    assert_working(&fake, &first).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn device_created_again_after_a_drop_works() {
    let (fake, broker) = start().await;

    for _ in 0..20 {
        let (device, _) = follow(&broker).await.unwrap();
        assert_working(&fake, &device).await;
        drop(device);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn device_can_be_created_again_while_its_state_is_queried() {
    let (fake, broker) = start().await;
    let (device, _) = follow(&broker).await.unwrap();
    device.on_connected(|_| {});
    let before = fake.commands().len();
    fake.add_light(TOPIC, Light::new().slow("Power1"));
    fake.publish(&format!("tele/{TOPIC}/LWT"), "Online");
    assert!(eventually(|| fake.commands().len() > before).await);

    drop(device);
    let (successor, _) = follow(&broker).await.unwrap();

    assert_working(&fake, &successor).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnected_device_leaves_its_successor_alone() {
    let (fake, broker) = start().await;
    let (first, _) = follow(&broker).await.unwrap();

    first.disconnect().await;
    let (successor, _) = follow(&broker).await.unwrap();
    first.disconnect().await;
    drop(first);

    assert_working(&fake, &successor).await;
    assert_eq!(broker.subscription_count().await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_creation_releases_the_topic() {
    let fake = FakeBroker::start();
    let broker = connect(&fake).await;
    assert!(broker.device(TOPIC).build().await.is_err());

    fake.add_light(TOPIC, Light::new());
    let (device, _) = follow(&broker).await.unwrap();

    assert_working(&fake, &device).await;
}
