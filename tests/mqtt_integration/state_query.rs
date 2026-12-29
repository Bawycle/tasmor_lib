// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Queries of the complete device state.

use tasmor_lib::PowerState;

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
