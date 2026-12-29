// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! State of the connection to the broker.

use tokio::sync::watch;

/// State of the connection to an MQTT broker.
///
/// Obtained from [`MqttBroker::watch_connection`](super::MqttBroker::watch_connection).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConnectionStatus {
    connected: bool,
    session: u64,
}

impl ConnectionStatus {
    /// Returns whether the broker is connected.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// Returns how many times the connection has been established.
    ///
    /// Two different values mean that the connection was lost in between, even
    /// if the loss was too short to be observed.
    #[must_use]
    pub fn session(&self) -> u64 {
        self.session
    }
}

/// Records that the connection has been established.
pub(super) fn record_connected(status: &watch::Sender<ConnectionStatus>) {
    status.send_modify(|status| {
        status.connected = true;
        status.session += 1;
    });
}

/// Records that the connection has been lost or closed.
pub(super) fn record_disconnected(status: &watch::Sender<ConnectionStatus>) {
    status.send_if_modified(|status| std::mem::replace(&mut status.connected, false));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_connection_starts_a_new_session() {
        let status = watch::Sender::new(ConnectionStatus::default());

        record_connected(&status);
        let first = *status.borrow();
        record_disconnected(&status);
        assert!(!status.borrow().is_connected());
        assert_eq!(status.borrow().session(), first.session());
        record_connected(&status);

        assert!(status.borrow().is_connected());
        assert_ne!(status.borrow().session(), first.session());
    }

    #[test]
    fn repeated_loss_is_not_a_change() {
        let status = watch::Sender::new(ConnectionStatus::default());
        let observer = status.subscribe();

        record_disconnected(&status);

        assert!(!observer.has_changed().unwrap());
    }
}
