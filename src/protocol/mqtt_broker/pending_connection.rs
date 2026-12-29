// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A connection attempt that can fail or be abandoned safely.

use std::mem::ManuallyDrop;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use paho_mqtt::{AsyncClient, ConnectOptions, ConnectToken};

/// A connection attempt in progress.
///
/// Paho keeps a clone of the client in the connection token, and releases it at
/// the end of the callback that reports the result. That callback runs with
/// Paho's global lock held, and destroying a client takes the same lock. If the
/// clone is the last one, the thread waits for itself, and every MQTT client of
/// the process is blocked for good.
///
/// This therefore keeps the client until Paho has released its clone, even if
/// the attempt is abandoned before its end.
pub(super) struct PendingConnection {
    client: AsyncClient,
    /// `None` once the result is known.
    token: Option<ConnectToken>,
}

impl PendingConnection {
    pub(super) fn start(client: &AsyncClient, options: ConnectOptions) -> Self {
        Self {
            client: client.clone(),
            token: Some(client.connect(options)),
        }
    }
}

impl Future for PendingConnection {
    type Output = paho_mqtt::Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(token) = &mut self.token else {
            return Poll::Pending;
        };
        let result = ready!(Pin::new(token).poll(cx));
        self.token = None;
        Poll::Ready(result.map(drop))
    }
}

impl Drop for PendingConnection {
    fn drop(&mut self) {
        match self.token.take() {
            None => wait_for_callback(&self.client),
            Some(token) => release_when_complete(token, self.client.clone()),
        }
    }
}

/// Waits until Paho has finished the callback in progress, if any.
///
/// Paho calls back with its global lock held, and this query takes that lock.
fn wait_for_callback(client: &AsyncClient) {
    let _ = client.is_connected();
}

/// Keeps the client until the attempt ends, without blocking the caller.
///
/// A thread rather than a task: the runtime may stop before the attempt ends.
fn release_when_complete(token: ConnectToken, client: AsyncClient) {
    // Not dropped if the thread cannot start: a leak is better than a block.
    let kept = ManuallyDrop::new((token, client));
    let waiting = std::thread::Builder::new()
        .name("tasmor-mqtt-release".to_string())
        .spawn(move || {
            let (token, client) = ManuallyDrop::into_inner(kept);
            let _ = token.wait();
            wait_for_callback(&client);
        });
    if let Err(error) = waiting {
        tracing::warn!(%error, "Cannot release an abandoned MQTT connection");
    }
}
