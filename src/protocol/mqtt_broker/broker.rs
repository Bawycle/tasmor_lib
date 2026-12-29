// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use paho_mqtt::{AsyncClient, QoS};
use tokio::sync::{Mutex, MutexGuard, mpsc, watch};

use crate::error::{DeviceError, ProtocolError};
use crate::protocol::TopicRouter;
use crate::protocol::response_collector::MqttMessage;
use crate::subscription::CallbackRegistry;

use super::builder::MqttBrokerBuilder;
use super::config::MqttBrokerConfig;
use super::connection::{ConnectionStatus, record_disconnected};
use super::events::IncomingMessage;

/// Device topics and whether the device is online, if it said so.
pub(crate) type DiscoveredTopics = BTreeMap<String, Option<bool>>;

/// MQTT filters that match the announcements of every device.
const DISCOVERY_FILTERS: [&str; 2] = ["tele/+/LWT", "tele/+/STATE"];

/// The device that follows a topic.
pub(super) struct DeviceSubscription {
    /// Channel to send command responses (RESULT, STATUS*) to the device.
    pub response_tx: mpsc::Sender<MqttMessage>,
    /// Router for dispatching messages to callbacks.
    pub router: TopicRouter,
}

pub(super) struct MqttBrokerInner {
    /// The paho-mqtt async client for publishing and subscribing.
    pub(super) client: AsyncClient,
    /// Devices being followed, by device topic.
    ///
    /// Never held while awaiting or while calling callbacks, which may create
    /// or drop devices.
    pub(super) subscriptions: parking_lot::RwLock<HashMap<String, Arc<DeviceSubscription>>>,
    /// Held while subscribing to device topics or unsubscribing from them, so
    /// that a late cleanup cannot undo the subscription of a newer device.
    pub(super) topic_operations: Mutex<()>,
    /// Configuration used for this connection.
    pub(super) config: MqttBrokerConfig,
    /// Connection status, shared with the paho callbacks that update it.
    pub(super) connection: Arc<watch::Sender<ConnectionStatus>>,
    /// Held for the duration of a discovery: only one runs at a time.
    pub(super) discovery: Mutex<()>,
    /// Topics found by the discovery in progress, if any.
    pub(super) discovered: parking_lot::Mutex<Option<DiscoveredTopics>>,
    /// Count of messages dropped because the bridge channel was full.
    pub(super) dropped_events: Arc<AtomicU64>,
}

/// An MQTT broker connection that can be shared across multiple devices.
///
/// This represents a persistent connection to an MQTT broker. It handles
/// connection management, message routing, and device subscriptions.
///
/// `MqttBroker` is cheaply cloneable (via `Arc`) and can be passed to
/// multiple devices that communicate through the same broker.
#[derive(Clone)]
pub struct MqttBroker {
    pub(super) inner: Arc<MqttBrokerInner>,
}

impl MqttBroker {
    /// Creates a new builder for configuring an MQTT broker connection.
    #[must_use]
    pub fn builder() -> MqttBrokerBuilder {
        MqttBrokerBuilder::default()
    }

    /// Returns whether the broker is currently connected.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.inner.connection.borrow().is_connected()
    }

    /// Observes the connection to the broker, with or without devices.
    ///
    /// The receiver always gives the latest status. A loss is visible there
    /// before the `on_disconnected` callbacks of the devices are called, which
    /// tells the loss of the broker from the loss of a device. A return is
    /// visible before the devices are subscribed again; use `on_reconnected` to
    /// know when a device can be used.
    ///
    /// A loss followed quickly by a return may be seen as a single change. The
    /// [`session`](ConnectionStatus::session) then differs from the previous one.
    ///
    /// Do not keep the value returned by `borrow()` for long: the connection
    /// status cannot be updated in the meantime.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # async fn example(broker: tasmor_lib::MqttBroker) {
    /// let mut connection = broker.watch_connection();
    /// while connection.changed().await.is_ok() {
    ///     let status = *connection.borrow_and_update();
    ///     println!("Broker connected: {}", status.is_connected());
    /// }
    /// # }
    /// ```
    #[must_use]
    pub fn watch_connection(&self) -> watch::Receiver<ConnectionStatus> {
        self.inner.connection.subscribe()
    }

    /// Returns the host address of the broker.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.inner.config.host
    }

    /// Returns the port of the broker.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.inner.config.port
    }

    /// Returns whether authentication is configured.
    #[must_use]
    pub fn has_credentials(&self) -> bool {
        self.inner.config.credentials.is_some()
    }

    /// Returns the command timeout for devices on this broker.
    #[must_use]
    pub fn command_timeout(&self) -> Duration {
        self.inner.config.command_timeout
    }

    /// Returns the MQTT client for internal use.
    pub(crate) fn client(&self) -> &AsyncClient {
        &self.inner.client
    }

    /// Creates a builder for a device that shares this broker's MQTT connection.
    ///
    /// This is the recommended way to create multiple devices on the same broker,
    /// as they will all share a single MQTT connection instead of each creating
    /// their own.
    ///
    /// A topic can be followed by one device at a time. Building a second one fails
    /// with [`DeviceError::TopicInUse`], until the first is dropped or disconnected.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::MqttBroker;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let broker = MqttBroker::builder()
    ///     .host("192.168.1.50")
    ///     .credentials("user", "pass")
    ///     .build()
    ///     .await?;
    ///
    /// // All devices share the same connection
    /// let (bulb, _) = broker.device("tasmota_bulb").build().await?;
    /// let (plug, _) = broker.device("tasmota_plug").build().await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn device(&self, topic: impl Into<String>) -> crate::device::BrokerDeviceBuilder<'_> {
        crate::device::BrokerDeviceBuilder::new(self, topic)
    }

    /// Reserves a topic for a device, before subscribing to it.
    ///
    /// From then on, messages of this topic are dispatched to `callbacks`.
    /// Returns the reservation and the receiver of command responses.
    ///
    /// # Errors
    ///
    /// Returns error if another device already follows this topic.
    pub(crate) fn reserve_topic(
        &self,
        topic: &str,
        callbacks: &Arc<CallbackRegistry>,
    ) -> Result<(TopicReservation, mpsc::Receiver<MqttMessage>), DeviceError> {
        let mut subscriptions = self.inner.subscriptions.write();
        let Entry::Vacant(entry) = subscriptions.entry(topic.to_string()) else {
            return Err(DeviceError::TopicInUse {
                topic: topic.to_string(),
            });
        };

        // Large enough for multi-message responses (e.g., Status 0)
        let (response_tx, response_rx) = mpsc::channel::<MqttMessage>(20);
        let router = TopicRouter::new();
        router.register(topic, callbacks);
        let subscription = Arc::new(DeviceSubscription {
            response_tx,
            router,
        });
        entry.insert(Arc::clone(&subscription));

        let reservation = TopicReservation {
            broker: self.clone(),
            topic: topic.to_string(),
            subscription,
        };
        Ok((reservation, response_rx))
    }

    /// Subscribes to the command responses and telemetry of a device.
    async fn subscribe_to_device(&self, topic: &str) -> Result<(), ProtocolError> {
        for filter in device_filters(topic) {
            self.inner
                .client
                .subscribe(&filter, QoS::AtLeastOnce)
                .await?;
        }
        tracing::debug!(device = %topic, "Subscribed to device topics");
        Ok(())
    }

    /// Unsubscribes from the topics of a device, unless a newer device has
    /// reserved them in the meantime.
    async fn unsubscribe_from_device(&self, topic: &str) {
        let _operation = self.inner.topic_operations.lock().await;
        if self.is_followed(topic) {
            return;
        }
        for filter in device_filters(topic) {
            if let Err(e) = self.inner.client.unsubscribe(&filter).await {
                tracing::warn!(filter = %filter, error = %e, "Failed to unsubscribe");
            }
        }
        tracing::debug!(device = %topic, "Unsubscribed from device topics");
    }

    /// Returns whether a device follows this topic.
    pub(crate) fn is_followed(&self, topic: &str) -> bool {
        self.inner.subscriptions.read().contains_key(topic)
    }

    /// Returns the devices being followed, without keeping the lock.
    fn followed_devices(&self) -> Vec<(String, Arc<DeviceSubscription>)> {
        let subscriptions = self.inner.subscriptions.read();
        subscriptions
            .iter()
            .map(|(topic, subscription)| (topic.clone(), Arc::clone(subscription)))
            .collect()
    }

    /// Routes an incoming message to the appropriate device subscriber.
    pub(super) fn route_message(&self, message: IncomingMessage) {
        let IncomingMessage {
            topic,
            payload,
            retained,
            ..
        } = message;
        let parts: Vec<&str> = topic.split('/').collect();
        if parts.len() < 3 {
            return;
        }

        let prefix = parts[0];
        let device_topic = parts[1];
        let suffix = parts[2];

        if prefix != "stat" && prefix != "tele" {
            return;
        }

        if prefix == "tele" {
            self.record_announcement(device_topic, suffix, &payload);
        }

        let subscription = self.inner.subscriptions.read().get(device_topic).cloned();
        let Some(sub) = subscription else {
            return;
        };

        sub.router.route_message(&topic, &payload, retained);

        if prefix == "stat" {
            let is_json_response = suffix == "RESULT" || suffix.starts_with("STATUS");
            if is_json_response {
                tracing::debug!(
                    topic = %topic,
                    device = %device_topic,
                    suffix = %suffix,
                    "Routing response to device"
                );
                let msg = MqttMessage::new(suffix.to_string(), payload);
                // Never wait here: this is the event loop of every device. The
                // channel only fills up when nobody is reading it, that is, with
                // results no command is waiting for. The next command discards
                // them before it is sent, so dropping one loses nothing.
                if let Err(mpsc::error::TrySendError::Full(msg)) = sub.response_tx.try_send(msg) {
                    tracing::debug!(
                        device = %device_topic,
                        suffix = %msg.topic_suffix,
                        "Response channel full, unread response dropped"
                    );
                }
            }
        }
    }

    /// Tells the devices about a change of the connection to the broker.
    ///
    /// A new session means that the connection was lost, even if the loss itself
    /// was not observed. Sessions are clean, so topics must be subscribed again.
    pub(super) async fn handle_connection_change(
        &self,
        previous: ConnectionStatus,
        current: ConnectionStatus,
    ) {
        let is_new_session = previous.session() != current.session();
        if previous.is_connected() && (is_new_session || !current.is_connected()) {
            tracing::warn!("MQTT connection lost");
            self.dispatch_disconnected_all();
        }
        if is_new_session && current.is_connected() {
            tracing::info!("MQTT broker reconnected, restoring subscriptions");
            self.restore_subscriptions().await;
        }
    }

    /// Resubscribes to all device topics and dispatches `on_reconnected` callbacks.
    async fn restore_subscriptions(&self) {
        {
            let _operation = self.inner.topic_operations.lock().await;
            if self.is_discovering()
                && let Err(e) = self.subscribe_to_announcements().await
            {
                tracing::error!(error = %e, "Failed to resume the discovery");
            }
        }

        for (topic, subscription) in self.followed_devices() {
            {
                let _operation = self.inner.topic_operations.lock().await;
                if !self.is_followed(&topic) {
                    continue;
                }
                if let Err(e) = self.subscribe_to_device(&topic).await {
                    tracing::error!(device = %topic, error = %e, "Failed to resubscribe to device topics");
                }
            }
            subscription.router.dispatch_reconnected_all();
        }
    }

    /// Dispatches disconnection event to all registered devices.
    fn dispatch_disconnected_all(&self) {
        for (topic, subscription) in self.followed_devices() {
            tracing::debug!(device = %topic, "Notifying device of disconnection");
            subscription.router.dispatch_disconnected_all();
        }
    }

    /// Disconnects from the broker.
    ///
    /// Closes the connection and cleans up all subscriptions.
    ///
    /// # Errors
    ///
    /// Returns error if the disconnect operation fails.
    pub async fn disconnect(&self) -> Result<(), ProtocolError> {
        tracing::info!(
            host = %self.inner.config.host,
            port = %self.inner.config.port,
            "Disconnecting from MQTT broker"
        );

        self.inner.subscriptions.write().clear();

        self.inner
            .client
            .disconnect(None)
            .await
            .map_err(ProtocolError::from)?;

        record_disconnected(&self.inner.connection);
        Ok(())
    }

    /// Returns the number of active device subscriptions.
    #[must_use]
    #[allow(clippy::unused_async)] // Public signature, kept for compatibility
    pub async fn subscription_count(&self) -> usize {
        self.inner.subscriptions.read().len()
    }

    /// Returns the number of MQTT messages dropped because the internal
    /// paho→Tokio bridge channel was full. Connection changes are never dropped.
    ///
    /// This is normally `0`. A non-zero value indicates the Tokio event loop
    /// could not drain incoming MQTT events fast enough — useful for diagnosing
    /// backpressure under sustained load. Poll it periodically or log it at
    /// `WARN` when non-zero.
    #[must_use]
    pub fn dropped_event_count(&self) -> u64 {
        self.inner.dropped_events.load(Ordering::Relaxed)
    }

    /// Starts collecting the topics of the devices that announce themselves.
    ///
    /// Waits for the end of any other discovery on this broker.
    ///
    /// # Errors
    ///
    /// Returns error if the MQTT subscription fails.
    pub(crate) async fn start_discovery(&self) -> Result<Discovery<'_>, ProtocolError> {
        let discovery = Discovery {
            broker: self,
            _exclusive: self.inner.discovery.lock().await,
        };
        // Retained announcements arrive as soon as the topics are subscribed.
        *self.inner.discovered.lock() = Some(DiscoveredTopics::new());
        let _operation = self.inner.topic_operations.lock().await;
        self.subscribe_to_announcements().await?;
        Ok(discovery)
    }

    /// Notes the topic of a device for the discovery in progress, if any.
    fn record_announcement(&self, topic: &str, suffix: &str, payload: &str) {
        let mut discovered = self.inner.discovered.lock();
        let Some(topics) = discovered.as_mut() else {
            return;
        };
        let online = match (suffix, payload) {
            ("LWT", "Online") => Some(true),
            ("LWT", "Offline") => Some(false),
            ("LWT" | "STATE", _) => None,
            _ => return,
        };
        let known = topics.entry(topic.to_string()).or_default();
        *known = online.or(*known);
    }

    /// Subscribes to the announcements of every device.
    async fn subscribe_to_announcements(&self) -> Result<(), ProtocolError> {
        for filter in DISCOVERY_FILTERS {
            self.inner.client.subscribe(filter, QoS::AtMostOnce).await?;
        }
        Ok(())
    }

    /// Unsubscribes from the announcements of every device, unless another
    /// discovery has started in the meantime.
    async fn unsubscribe_from_announcements(&self) {
        let _operation = self.inner.topic_operations.lock().await;
        if self.is_discovering() {
            return;
        }
        for filter in DISCOVERY_FILTERS {
            if let Err(e) = self.inner.client.unsubscribe(filter).await {
                tracing::warn!(filter = %filter, error = %e, "Failed to unsubscribe");
            }
        }
    }

    fn is_discovering(&self) -> bool {
        self.inner.discovered.lock().is_some()
    }
}

/// A discovery in progress. It ends when this is dropped.
pub(crate) struct Discovery<'a> {
    broker: &'a MqttBroker,
    _exclusive: MutexGuard<'a, ()>,
}

impl Discovery<'_> {
    /// Ends the discovery and returns the topics found.
    pub(crate) fn finish(self) -> DiscoveredTopics {
        let discovered = self.broker.inner.discovered.lock().take();
        discovered.unwrap_or_default()
    }
}

impl Drop for Discovery<'_> {
    fn drop(&mut self) {
        *self.broker.inner.discovered.lock() = None;
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let broker = self.broker.clone();
            runtime.spawn(async move { broker.unsubscribe_from_announcements().await });
        }
    }
}

/// Exclusive right of a device to follow a topic.
///
/// The topic becomes available again as soon as this is released or dropped.
/// The MQTT unsubscription follows, in the background if necessary.
pub(crate) struct TopicReservation {
    broker: MqttBroker,
    topic: String,
    subscription: Arc<DeviceSubscription>,
}

impl TopicReservation {
    /// Subscribes to the reserved topic.
    ///
    /// Retained messages reach the device's callbacks from this point.
    pub(crate) async fn subscribe(&self) -> Result<(), ProtocolError> {
        let _operation = self.broker.inner.topic_operations.lock().await;
        self.broker.subscribe_to_device(&self.topic).await
    }

    /// Makes the topic available, then unsubscribes from it.
    ///
    /// Does nothing if the topic was already released.
    pub(crate) async fn release(&self) {
        if self.free_topic() {
            self.broker.unsubscribe_from_device(&self.topic).await;
        }
    }

    /// Removes the device from the broker. Returns `false` if it was no longer
    /// there, even if a newer device now follows the same topic.
    fn free_topic(&self) -> bool {
        let mut subscriptions = self.broker.inner.subscriptions.write();
        let is_own = subscriptions
            .get(&self.topic)
            .is_some_and(|current| Arc::ptr_eq(current, &self.subscription));
        if is_own {
            subscriptions.remove(&self.topic);
        }
        is_own
    }
}

impl Drop for TopicReservation {
    fn drop(&mut self) {
        if !self.free_topic() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(device = %self.topic, "No Tokio runtime, topics stay subscribed");
            return;
        };
        let broker = self.broker.clone();
        let topic = std::mem::take(&mut self.topic);
        runtime.spawn(async move { broker.unsubscribe_from_device(&topic).await });
    }
}

/// MQTT filters for the command responses and the telemetry of a device.
fn device_filters(topic: &str) -> [String; 2] {
    [format!("stat/{topic}/+"), format!("tele/{topic}/+")]
}

impl std::fmt::Debug for MqttBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MqttBroker")
            .field("host", &self.inner.config.host)
            .field("port", &self.inner.config.port)
            .field("connected", &self.is_connected())
            .finish()
    }
}
