// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A device whose events can be subscribed to before it is followed.

use std::sync::Arc;

use crate::capabilities::Capabilities;
use crate::device::Device;
use crate::error::Error;
use crate::protocol::{MqttBroker, SharedMqttClient};
use crate::subscription::CallbackRegistry;

/// An MQTT device that is not followed yet.
///
/// Created by calling `build_detached()` on the builder returned by
/// [`MqttBroker::device`].
/// Register callbacks with [`Subscribable`](crate::subscription::Subscribable),
/// then call [`attach`](Self::attach) to follow the device. No command can be
/// sent before that.
///
/// The broker retains the last announcement of each device and sends it as soon
/// as its topic is subscribed. Callbacks registered here receive it, unlike those
/// registered on a [`Device`] that is already followed:
///
/// - [`on_disconnected`](crate::subscription::Subscribable::on_disconnected) is
///   called if the device is offline;
/// - [`on_connected`](crate::subscription::Subscribable::on_connected) is called
///   if it is online, with its state, as soon as it answers.
///
/// # Examples
///
/// ```no_run
/// use tasmor_lib::subscription::Subscribable;
/// use tasmor_lib::{Capabilities, MqttBroker};
///
/// # async fn example(broker: MqttBroker) -> tasmor_lib::Result<()> {
/// let detached = broker
///     .device("tasmota_bulb")
///     .with_capabilities(Capabilities::rgbcct_light())
///     .build_detached();
///
/// detached.on_connected(|state| println!("Online, power: {:?}", state.power(1)));
/// detached.on_disconnected(|| println!("Offline"));
///
/// let device = detached.attach().await?;
/// # Ok(())
/// # }
/// ```
#[must_use = "a detached device receives nothing until `attach` is called"]
pub struct DetachedDevice {
    broker: MqttBroker,
    topic: String,
    capabilities: Capabilities,
    pub(super) callbacks: Arc<CallbackRegistry>,
}

impl DetachedDevice {
    pub(super) fn new(broker: MqttBroker, topic: String, capabilities: Capabilities) -> Self {
        Self {
            broker,
            topic,
            capabilities,
            callbacks: Arc::new(CallbackRegistry::new()),
        }
    }

    /// Returns the MQTT topic of the device.
    #[must_use]
    pub fn topic(&self) -> &str {
        &self.topic
    }

    /// Follows the device, without waiting for it.
    ///
    /// This subscribes to the topics of the device and sends it no command, so
    /// it takes the same time whether the device is reachable or not.
    ///
    /// # Errors
    ///
    /// Returns error if another device already follows this topic
    /// ([`DeviceError::TopicInUse`](crate::error::DeviceError::TopicInUse)), or
    /// if the MQTT subscription fails.
    pub async fn attach(self) -> Result<Device<SharedMqttClient>, Error> {
        let client = SharedMqttClient::reserve(&self.broker, self.topic, &self.callbacks)?;
        let device = Device::with_callbacks(client, self.capabilities, self.callbacks);
        // Watch first: the retained announcement comes with the subscription.
        device.watch_availability();
        device.protocol.subscribe().await?;
        Ok(device)
    }
}

impl std::fmt::Debug for DetachedDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetachedDevice")
            .field("topic", &self.topic)
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}
