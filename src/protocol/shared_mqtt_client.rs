// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shared MQTT client that uses a broker's connection.
//!
//! This client shares the MQTT connection from an [`MqttBroker`] instead of
//! creating its own connection. This is more efficient when managing multiple
//! devices on the same broker.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use paho_mqtt::{Message, QoS};
use tokio::sync::{Mutex, mpsc};

use crate::command::{Command, StatusCommand};
use crate::error::{DeviceError, ProtocolError};
use crate::protocol::response_collector::{MqttMessage, ResponseSpec, collect_responses};
use crate::protocol::{CommandResponse, Protocol};
use crate::subscription::CallbackRegistry;

use super::mqtt_broker::{MqttBroker, TopicReservation};

/// MQTT client that shares a broker's connection.
///
/// This client uses the connection from an [`MqttBroker`](super::MqttBroker),
/// which is efficient when managing multiple devices on the same broker.
///
/// This client is created via [`MqttBroker::device()`](super::MqttBroker::device).
///
/// # Disconnection
///
/// When you're done with a device, call [`disconnect()`](Self::disconnect) to
/// unsubscribe from its MQTT topics and wait for the result. Dropping the client
/// releases the topic at once as well, and unsubscribes in the background.
///
/// ```no_run
/// # async fn example() -> tasmor_lib::Result<()> {
/// use tasmor_lib::MqttBroker;
///
/// let broker = MqttBroker::builder().host("192.168.1.50").build().await?;
/// let (device, _) = broker.device("tasmota").build().await?;
///
/// device.power_on().await?;
/// device.disconnect().await;  // Clean shutdown
/// # Ok(())
/// # }
/// ```
pub struct SharedMqttClient {
    channel: Arc<CommandChannel>,
    /// Right to follow the topic. `None` for a client that only borrows the
    /// command channel of a device.
    reservation: Option<TopicReservation>,
}

/// Exchanges commands and responses with one device.
pub(crate) struct CommandChannel {
    /// The shared paho-mqtt async client for publishing.
    client: paho_mqtt::AsyncClient,
    /// The device topic (e.g., `tasmota_bulb`).
    topic: String,
    /// Receives command responses (with topic suffix metadata).
    response_rx: Mutex<mpsc::Receiver<MqttMessage>>,
    /// Whether the device has been disconnected.
    disconnected: AtomicBool,
    /// Timeout for waiting on command responses.
    command_timeout: Duration,
}

impl SharedMqttClient {
    /// Reserves a device topic on a broker, without subscribing to it yet.
    ///
    /// Messages will be dispatched to `callbacks`, including those the broker
    /// retained.
    ///
    /// # Errors
    ///
    /// Returns error if another device already follows this topic.
    pub(crate) fn reserve(
        broker: &MqttBroker,
        topic: String,
        callbacks: &Arc<CallbackRegistry>,
    ) -> Result<Self, DeviceError> {
        let (reservation, response_rx) = broker.reserve_topic(&topic, callbacks)?;
        Ok(Self {
            channel: Arc::new(CommandChannel {
                client: broker.client().clone(),
                topic,
                response_rx: Mutex::new(response_rx),
                disconnected: AtomicBool::new(false),
                command_timeout: broker.command_timeout(),
            }),
            reservation: Some(reservation),
        })
    }

    /// Subscribes to the topics of the device, which starts its events.
    ///
    /// # Errors
    ///
    /// Returns error if the MQTT subscription fails.
    pub(crate) async fn subscribe(&self) -> Result<(), ProtocolError> {
        match &self.reservation {
            Some(reservation) => reservation.subscribe().await,
            None => Ok(()),
        }
    }

    /// Creates a client that sends commands through the channel of a device,
    /// without preventing its topic from being released.
    pub(crate) fn borrowing(channel: Arc<CommandChannel>) -> Self {
        Self {
            channel,
            reservation: None,
        }
    }

    /// Returns the command channel, for use with [`Self::borrowing`].
    pub(crate) fn command_channel(&self) -> Weak<CommandChannel> {
        Arc::downgrade(&self.channel)
    }

    /// Queries one part of the status, and waits for the topic of that part.
    ///
    /// Unlike [`send_command`](Protocol::send_command), this does not take the
    /// next message for the answer: a result meant for another program is
    /// ignored. Not for `Status 0`, which has several parts.
    ///
    /// # Errors
    ///
    /// Returns error if the command cannot be sent, or if this part does not
    /// arrive before the command timeout.
    pub(crate) async fn query_status_part(
        &self,
        part: StatusCommand,
    ) -> Result<CommandResponse, ProtocolError> {
        let payload = part.mqtt_payload();
        let spec = ResponseSpec::multiple(
            vec![format!("STATUS{payload}")],
            self.channel.command_timeout,
        );
        self.channel
            .exchange(&part.mqtt_topic_suffix(), &payload, &spec)
            .await
    }

    /// Returns the device topic.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.channel.topic
    }

    /// Disconnects and cleans up MQTT subscriptions.
    ///
    /// This only unsubscribes this device from its topics; the shared broker
    /// connection remains open for other devices. The topic can be followed by
    /// a new device from then on.
    ///
    /// This method is idempotent — calling it multiple times is safe.
    pub async fn disconnect(&self) {
        if self.channel.disconnected.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(reservation) = &self.reservation {
            reservation.release().await;
        }
        tracing::debug!(topic = %self.topic(), "Device disconnected");
    }

    /// Returns whether this client has been disconnected.
    #[must_use]
    pub fn is_disconnected(&self) -> bool {
        self.channel.disconnected.load(Ordering::SeqCst)
    }
}

impl CommandChannel {
    /// Publishes a command to the device's `cmnd/<topic>/<command>` topic.
    async fn publish_command(&self, command: &str, payload: &str) -> Result<(), ProtocolError> {
        let topic = format!("cmnd/{}/{command}", self.topic);

        tracing::debug!(topic = %topic, payload = %payload, "Publishing shared MQTT command");

        let msg = Message::new(topic, payload.to_string(), QoS::AtLeastOnce);
        self.client
            .publish(msg)
            .await
            .map_err(ProtocolError::from)?;
        Ok(())
    }

    /// Sends a command and collects its responses according to the given specification.
    ///
    /// For single-response commands, waits for one message.
    /// For multi-response commands (like Status 0), collects multiple messages
    /// and merges them into a single JSON response.
    ///
    /// Tasmota responses do not identify the command they answer, so exchanges
    /// with a device must not overlap. The response channel stays locked for the
    /// whole exchange, which makes concurrent commands wait for their turn.
    async fn exchange(
        &self,
        command: &str,
        payload: &str,
        spec: &ResponseSpec,
    ) -> Result<CommandResponse, ProtocolError> {
        let mut rx = self.response_rx.lock().await;
        drain_stale_responses(&mut rx);
        self.publish_command(command, payload).await?;
        let body = collect_responses(&mut rx, spec, self.command_timeout).await?;
        Ok(CommandResponse::new(body))
    }
}

/// Discards messages received since the last exchange.
fn drain_stale_responses(rx: &mut mpsc::Receiver<MqttMessage>) {
    let mut count = 0;
    while rx.try_recv().is_ok() {
        count += 1;
    }
    if count > 0 {
        tracing::debug!(count, "Drained stale MQTT responses");
    }
}

impl Protocol for SharedMqttClient {
    async fn send_command<C: Command + Sync>(
        &self,
        command: &C,
    ) -> Result<CommandResponse, ProtocolError> {
        let cmd_name = command.mqtt_topic_suffix();
        let payload = command.mqtt_payload();
        let response_spec = command.response_spec();

        self.channel
            .exchange(&cmd_name, &payload, &response_spec)
            .await
    }

    async fn send_raw(&self, command: &str) -> Result<CommandResponse, ProtocolError> {
        let parts: Vec<&str> = command.splitn(2, ' ').collect();
        let (cmd_name, payload) = match parts.as_slice() {
            [name] => (*name, ""),
            [name, payload] => (*name, *payload),
            _ => {
                return Err(ProtocolError::InvalidAddress(
                    "Invalid command format".to_string(),
                ));
            }
        };

        self.channel
            .exchange(cmd_name, payload, &ResponseSpec::Single)
            .await
    }
}

impl Drop for SharedMqttClient {
    fn drop(&mut self) {
        // Tell the clients that borrow the channel that the device is gone.
        // Dropping the reservation then releases the topic.
        if self.reservation.is_some() {
            self.channel.disconnected.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_client_implements_protocol() {
        fn assert_protocol<T: Protocol>() {}
        assert_protocol::<SharedMqttClient>();
    }
}
