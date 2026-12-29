// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Detection of the capabilities of a device.

use tasmor_lib::error::{ParseError, ProtocolError};
use tasmor_lib::{Capabilities, CapabilitiesBuilder, Error};

use crate::fake_broker::{FakeBroker, Light};
use crate::{TOPIC, connect};

/// A color light that measures its energy.
fn described_light() -> Light {
    Light::new()
        .with_runtime_state(r#"{"Dimmer":42,"HSBColor":"9,9,42","CT":300}"#)
        .with_status("10", r#"{"StatusSNS":{"ENERGY":{"Power":5}}}"#)
}

fn every_capability() -> Capabilities {
    CapabilitiesBuilder::new()
        .with_dimmer_control()
        .with_rgb_control()
        .with_color_temperature_control()
        .with_energy_monitoring()
        .build()
}

async fn detect(light: Light) -> Result<Capabilities, Error> {
    let fake = FakeBroker::start();
    fake.add_light(TOPIC, light);
    let (device, _) = connect(&fake).await.device(TOPIC).build().await?;
    Ok(device.capabilities().clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn complete_answers_give_every_capability() {
    let capabilities = detect(described_light()).await.unwrap();

    assert_eq!(capabilities, every_capability());
}

#[tokio::test(flavor = "multi_thread")]
async fn absent_features_are_not_an_error() {
    let capabilities = detect(Light::new()).await.unwrap();

    assert_eq!(capabilities, Capabilities::basic());
}

#[tokio::test(flavor = "multi_thread")]
async fn every_relay_is_detected() {
    let names = r#"{"Status":{"Module":18,"FriendlyName":["A","B","C","D"],"Power":"1111"}}"#;

    let capabilities = detect(Light::new().with_status("", names)).await.unwrap();

    assert_eq!(capabilities.power_channels(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_is_an_error() {
    for suffix in ["", "10", "11"] {
        let result = detect(described_light().losing_status(suffix)).await;

        assert!(
            matches!(result, Err(Error::Protocol(ProtocolError::Timeout(_)))),
            "without STATUS{suffix}: {result:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_without_its_content_is_an_error() {
    for (suffix, content) in [("", "Status"), ("10", "StatusSNS"), ("11", "StatusSTS")] {
        let result = detect(described_light().with_status(suffix, "{}")).await;

        assert!(
            matches!(&result, Err(Error::Parse(ParseError::MissingField(field))) if field == content),
            "empty STATUS{suffix}: {result:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn results_of_other_commands_are_not_taken_for_the_answer() {
    let light = described_light().shared_with_another_program();

    let capabilities = detect(light).await.unwrap();

    assert_eq!(capabilities, every_capability());
}
