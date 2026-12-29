// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Builder for creating devices via an `MqttBroker` connection.

use std::sync::Arc;

use crate::capabilities::Capabilities;
use crate::command::StatusCommand;
use crate::device::{DetachedDevice, Device};
use crate::error::{Error, ParseError};
use crate::protocol::{MqttBroker, SharedMqttClient};
use crate::response::StatusResponse;
use crate::state::DeviceState;
use crate::subscription::CallbackRegistry;

/// Builder for creating devices that share a broker's MQTT connection.
///
/// This builder is created via [`MqttBroker::device()`] and creates devices
/// that share the broker's MQTT connection instead of creating their own.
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
#[derive(Debug)]
pub struct BrokerDeviceBuilder<'a> {
    broker: &'a MqttBroker,
    topic: String,
    capabilities: Option<Capabilities>,
}

impl<'a> BrokerDeviceBuilder<'a> {
    /// Creates a new builder for a device on the given broker.
    pub(crate) fn new(broker: &'a MqttBroker, topic: impl Into<String>) -> Self {
        Self {
            broker,
            topic: topic.into(),
            capabilities: None,
        }
    }

    /// Sets the device capabilities manually (skips auto-detection).
    ///
    /// Use this when you know the device capabilities and want to avoid
    /// the detection queries. The state of the device is still queried.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = Some(capabilities);
        self
    }

    /// Builds the device with auto-detection of capabilities.
    ///
    /// This will query the device status to detect capabilities, then query
    /// the device for its current state (power, energy, colors, etc.).
    ///
    /// Returns a tuple of `(Device, DeviceState)` where `DeviceState` contains
    /// the initial values for all supported capabilities.
    ///
    /// Detection needs three answers. If one is lost, this returns an error
    /// rather than a device with missing capabilities, and can be called again
    /// on a new builder. A capability is only absent if the device answered
    /// without it.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - Another device already follows this topic
    ///   ([`DeviceError::TopicInUse`](crate::error::DeviceError::TopicInUse))
    /// - Subscription to device topics fails
    /// - Capability detection fails, even for a single answer
    /// - Initial state query fails
    ///
    /// Use [`build_detached`](Self::build_detached) for a device that may be
    /// unreachable.
    pub async fn build(self) -> Result<(Device<SharedMqttClient>, DeviceState), Error> {
        let callbacks = Arc::new(CallbackRegistry::new());
        let client = SharedMqttClient::reserve(self.broker, self.topic, &callbacks)?;
        client.subscribe().await?;

        // Use provided capabilities or auto-detect
        let capabilities = if let Some(caps) = self.capabilities {
            caps
        } else {
            detect_capabilities(&client).await?
        };

        let device = Device::with_callbacks(client, capabilities, callbacks);
        device.watch_availability();

        // Query initial state
        let initial_state = device.query_state().await?;

        Ok((device, initial_state))
    }

    /// Builds the device without probing for capabilities.
    ///
    /// Use this when you've set capabilities manually via [`with_capabilities`](Self::with_capabilities).
    /// Still queries the device for its current state.
    ///
    /// Returns a tuple of `(Device, DeviceState)` where `DeviceState` contains
    /// the initial values for all supported capabilities.
    ///
    /// If capabilities were not set, defaults to [`Capabilities::default()`].
    ///
    /// # Errors
    ///
    /// Returns error if another device already follows this topic
    /// ([`DeviceError::TopicInUse`](crate::error::DeviceError::TopicInUse)), if
    /// subscription fails or if the device does not answer. Use
    /// [`build_detached`](Self::build_detached) for a device that may be
    /// unreachable.
    pub async fn build_without_probe(
        self,
    ) -> Result<(Device<SharedMqttClient>, DeviceState), Error> {
        let callbacks = Arc::new(CallbackRegistry::new());
        let client = SharedMqttClient::reserve(self.broker, self.topic, &callbacks)?;
        client.subscribe().await?;
        let capabilities = self.capabilities.unwrap_or_default();

        let device = Device::with_callbacks(client, capabilities, callbacks);
        device.watch_availability();

        // Query initial state
        let initial_state = device.query_state().await?;

        Ok((device, initial_state))
    }

    /// Prepares the device without following it or contacting it.
    ///
    /// Register callbacks on the result, then call
    /// [`DetachedDevice::attach`]. Use this for a device that may be switched
    /// off: neither step waits for it, and its callbacks receive the
    /// announcement retained by the broker.
    ///
    /// If capabilities were not set, defaults to [`Capabilities::default()`].
    pub fn build_detached(self) -> DetachedDevice {
        DetachedDevice::new(
            self.broker.clone(),
            self.topic,
            self.capabilities.unwrap_or_default(),
        )
    }
}

/// Asks a device to describe itself.
///
/// Every part of the description is required: Tasmota always sends them, even
/// for a device without light or sensor. A missing part therefore means that
/// the answer was lost, not that the device lacks the capability.
async fn detect_capabilities(client: &SharedMqttClient) -> Result<Capabilities, Error> {
    // Relays and module. `Status 1` does not contain them.
    let device = query_status(client, StatusCommand::abbreviated()).await?;
    // Light features
    let state = query_status(client, StatusCommand::state()).await?;
    // Energy monitoring
    let sensors = query_status(client, StatusCommand::sensors()).await?;

    Ok(Capabilities::from_status(&StatusResponse {
        status: Some(required("Status", device.status)?),
        sensor_status: Some(required("StatusSTS", state.sensor_status)?),
        sensors: Some(required("StatusSNS", sensors.sensors)?),
        ..StatusResponse::default()
    }))
}

async fn query_status(
    client: &SharedMqttClient,
    part: StatusCommand,
) -> Result<StatusResponse, Error> {
    let response = client.query_status_part(part).await?;
    Ok(response.parse()?)
}

fn required<T>(name: &str, content: Option<T>) -> Result<T, ParseError> {
    content.ok_or_else(|| ParseError::MissingField(name.to_string()))
}
