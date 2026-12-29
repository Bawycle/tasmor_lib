// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Loss and return of the connection to the broker.

use crate::fake_broker::FakeBroker;
use crate::{connect, eventually};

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
