// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Event loop of a broker connection.

use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::{mpsc, watch};

use super::broker::{MqttBroker, MqttBrokerInner};
use super::connection::ConnectionStatus;

/// A message forwarded from paho-mqtt's callback to the Tokio event loop.
pub(super) struct IncomingMessage {
    /// Session during which the message was received.
    pub(super) session: u64,
    pub(super) topic: String,
    pub(super) payload: String,
    /// Whether the broker had stored the message before the subscription.
    pub(super) retained: bool,
}

/// Forwards a message into the bounded bridge channel without blocking.
///
/// The paho callback runs on a synchronous C thread that must never block, so
/// this uses `try_send`. When the channel is full the message is dropped, the
/// drop counter is incremented, and a warning is logged — making backpressure
/// observable rather than silently growing memory (the unbounded alternative).
///
/// Connection changes do not go through this channel, so they are never lost.
pub(super) fn try_forward(
    tx: &mpsc::Sender<IncomingMessage>,
    message: IncomingMessage,
    drop_counter: &AtomicU64,
) {
    if tx.try_send(message).is_err() {
        drop_counter.fetch_add(1, Ordering::Relaxed);
        tracing::warn!("MQTT message channel full — message dropped");
    }
}

/// Handles connection changes and incoming messages, until the broker is dropped.
///
/// Connection changes come first. Messages still waiting when the connection is
/// lost are discarded: handled later, they would pass for current ones.
///
/// `handled` is the connection status already known to the devices.
pub(super) async fn run_event_loop(
    mut messages: mpsc::Receiver<IncomingMessage>,
    mut connection: watch::Receiver<ConnectionStatus>,
    mut handled: ConnectionStatus,
    broker: Weak<MqttBrokerInner>,
) {
    loop {
        let message = tokio::select! {
            biased;
            changed = connection.changed() => match changed {
                Ok(()) => None,
                Err(_) => break,
            },
            message = messages.recv() => match message {
                Some(message) => Some(message),
                None => break,
            },
        };
        let Some(inner) = broker.upgrade() else {
            break;
        };
        let broker = MqttBroker { inner };

        let current = *connection.borrow_and_update();
        broker.handle_connection_change(handled, current).await;
        handled = current;

        if let Some(message) = message
            && current.is_connected()
            && message.session == current.session()
        {
            tracing::debug!(
                topic = %message.topic,
                payload = %message.payload,
                "MQTT message received"
            );
            broker.route_message(message);
        }
    }
    tracing::info!("MQTT broker event loop ended");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> IncomingMessage {
        IncomingMessage {
            session: 1,
            topic: "tele/lamp/STATE".to_string(),
            payload: "{}".to_string(),
            retained: false,
        }
    }

    #[test]
    fn try_forward_succeeds_on_open_channel() {
        let (tx, _rx) = mpsc::channel(4);
        let counter = AtomicU64::new(0);

        try_forward(&tx, message(), &counter);

        assert_eq!(counter.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn try_forward_increments_counter_on_full_channel() {
        // Capacity 1, no consumer: first send fills it, second must be dropped.
        let (tx, _rx) = mpsc::channel(1);
        let counter = AtomicU64::new(0);

        try_forward(&tx, message(), &counter);
        assert_eq!(counter.load(Ordering::Relaxed), 0);

        try_forward(&tx, message(), &counter);
        assert_eq!(counter.load(Ordering::Relaxed), 1);
    }
}
