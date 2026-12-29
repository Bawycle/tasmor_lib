// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! MQTT device auto-discovery for Tasmota devices.
//!
//! This module provides functionality to automatically discover Tasmota devices
//! on an MQTT broker by listening for their telemetry messages.
//!
//! # Discovery Mechanism
//!
//! The discovery process works by subscribing to wildcard MQTT topics:
//!
//! - `tele/+/LWT` - Last Will Testament messages (device online/offline status)
//! - `tele/+/STATE` - Periodic state messages from devices
//!
//! The broker retains the LWT message of each Tasmota device, so devices are
//! found without sending them any command, even if they are switched off.
//!
//! [`MqttBroker::discover_topics`] returns the topics found.
//! [`MqttBroker::discover_devices`] also creates a [`Device`] for each new one.
//!
//! # Examples
//!
//! ## Discovery via `MqttBroker` (Recommended)
//!
//! ```no_run
//! use tasmor_lib::MqttBroker;
//! use std::time::Duration;
//!
//! # async fn example() -> tasmor_lib::Result<()> {
//! // Connect to broker
//! let broker = MqttBroker::builder()
//!     .host("192.168.1.50")
//!     .port(1883)
//!     .credentials("user", "password")
//!     .build()
//!     .await?;
//!
//! // Discover devices (10 second timeout)
//! let devices = broker.discover_devices(Duration::from_secs(10)).await?;
//!
//! println!("Found {} devices:", devices.len());
//! for (device, state) in &devices {
//!     println!("  - Power: {:?}", state.power(1));
//! }
//! # Ok(())
//! # }
//! ```
//!
//! ## Standalone Discovery (Convenience)
//!
//! For one-off discovery, creating a broker connection for you:
//!
//! ```no_run
//! use tasmor_lib::discovery::{discover_devices, DiscoveryOptions};
//! use std::time::Duration;
//!
//! # async fn example() -> tasmor_lib::Result<()> {
//! let options = DiscoveryOptions::new()
//!     .with_timeout(Duration::from_secs(10))
//!     .with_credentials("user", "pass");
//!
//! let (broker, devices) = discover_devices("192.168.1.50", Some(options)).await?;
//!
//! for (device, state) in &devices {
//!     device.power_toggle().await?;
//! }
//!
//! // Disconnect when done
//! broker.disconnect().await?;
//! # Ok(())
//! # }
//! ```

use std::time::Duration;

use crate::credentials::Credentials;
use crate::device::Device;
use crate::error::Error;
use crate::protocol::{MqttBroker, SharedMqttClient};
use crate::state::DeviceState;

/// Default discovery timeout.
const DEFAULT_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);

/// A device topic found on a broker.
///
/// Returned by [`MqttBroker::discover_topics`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiscoveredTopic {
    /// The device topic, as expected by [`MqttBroker::device`].
    pub topic: String,
    /// Whether the device is online, according to its LWT message. `None` if
    /// none was received.
    pub online: Option<bool>,
}

/// Options for standalone MQTT device discovery.
///
/// Use this when calling [`discover_devices`] without an existing broker connection.
/// When using [`MqttBroker::discover_devices`], only the timeout is needed.
///
/// # Examples
///
/// ```
/// use tasmor_lib::discovery::DiscoveryOptions;
/// use std::time::Duration;
///
/// let options = DiscoveryOptions::new()
///     .with_timeout(Duration::from_secs(10))
///     .with_credentials("user", "pass");
/// ```
#[derive(Debug, Clone, Default)]
pub struct DiscoveryOptions {
    /// How long to listen for device announcements.
    timeout: Option<Duration>,
    /// MQTT broker credentials.
    credentials: Option<Credentials>,
    /// MQTT broker port (default: 1883).
    port: Option<u16>,
}

impl DiscoveryOptions {
    /// Creates a new `DiscoveryOptions` with default settings.
    ///
    /// Default timeout is 5 seconds.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the discovery timeout.
    ///
    /// This is how long the discovery process will listen for device
    /// announcements before returning the discovered devices.
    ///
    /// # Arguments
    ///
    /// * `timeout` - The discovery timeout duration
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sets the MQTT broker credentials.
    ///
    /// # Arguments
    ///
    /// * `username` - MQTT broker username
    /// * `password` - MQTT broker password
    #[must_use]
    pub fn with_credentials(
        mut self,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        self.credentials = Some(Credentials::new(username, password));
        self
    }

    /// Sets the MQTT broker port.
    ///
    /// Default is 1883.
    #[must_use]
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = Some(port);
        self
    }

    /// Returns the discovery timeout.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        self.timeout.unwrap_or(DEFAULT_DISCOVERY_TIMEOUT)
    }

    /// Returns the credentials if set.
    #[must_use]
    pub fn credentials(&self) -> Option<(&str, &str)> {
        self.credentials
            .as_ref()
            .map(|c| (c.username(), c.password()))
    }

    /// Returns the port if set.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(1883)
    }
}

impl MqttBroker {
    /// Finds the topics of the Tasmota devices on this broker.
    ///
    /// This only listens: it sends no command, creates no device and does not
    /// affect the devices already followed, whose topics are part of the result.
    /// Topics are sorted.
    ///
    /// Devices that are switched off are found as well, since the broker retains
    /// their last announcement. This also applies to devices removed long ago,
    /// until that message is deleted from the broker. A device without a
    /// retained announcement is only found if it publishes its periodic state
    /// before the timeout.
    ///
    /// Two discoveries on the same broker run one after the other.
    ///
    /// # Errors
    ///
    /// Returns error if subscription to discovery topics fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::time::Duration;
    ///
    /// # async fn example(broker: tasmor_lib::MqttBroker) -> tasmor_lib::Result<()> {
    /// for found in broker.discover_topics(Duration::from_secs(2)).await? {
    ///     println!("{} (online: {:?})", found.topic, found.online);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn discover_topics(&self, timeout: Duration) -> Result<Vec<DiscoveredTopic>, Error> {
        let discovery = self.start_discovery().await?;
        tokio::time::sleep(timeout).await;
        let topics: Vec<_> = discovery
            .finish()
            .into_iter()
            .map(|(topic, online)| DiscoveredTopic { topic, online })
            .collect();
        tracing::info!(count = topics.len(), "Discovered device topics");
        Ok(topics)
    }

    /// Discovers new Tasmota devices on this broker.
    ///
    /// This method listens for Tasmota device announcements and returns
    /// ready-to-use [`Device`] instances with their initial state.
    ///
    /// # Discovery Process
    ///
    /// 1. Finds the device topics, like [`discover_topics`](Self::discover_topics)
    /// 2. Leaves out topics that a device already follows on this broker, and
    ///    devices announced as offline
    /// 3. Creates a [`Device`] instance for each remaining topic, and queries its
    ///    capabilities and initial state
    ///
    /// # Arguments
    ///
    /// * `timeout` - How long to listen for device announcements
    ///
    /// # Returns
    ///
    /// A vector of `(Device, DeviceState)` tuples for each discovered device.
    /// Devices that fail to respond to status queries are skipped, with a warning
    /// in the log. A single lost answer is enough: a device is never returned with
    /// incomplete capabilities.
    ///
    /// # Errors
    ///
    /// Returns error if subscription to discovery topics fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::MqttBroker;
    /// use std::time::Duration;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let broker = MqttBroker::builder()
    ///     .host("192.168.1.50")
    ///     .credentials("user", "pass")
    ///     .build()
    ///     .await?;
    ///
    /// let devices = broker.discover_devices(Duration::from_secs(10)).await?;
    ///
    /// for (device, state) in devices {
    ///     println!("Found device with power state: {:?}", state.power(1));
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn discover_devices(
        &self,
        timeout: Duration,
    ) -> Result<Vec<(Device<SharedMqttClient>, DeviceState)>, Error> {
        let mut topics = self.discover_topics(timeout).await?;
        topics.retain(|found| found.online != Some(false) && !self.is_followed(&found.topic));

        // Create devices for each discovered topic
        let mut devices = Vec::with_capacity(topics.len());

        for DiscoveredTopic { topic, .. } in topics {
            tracing::debug!(topic = %topic, "Creating device for discovered topic");

            match self.device(&topic).build().await {
                Ok(device_and_state) => {
                    tracing::info!(topic = %topic, "Successfully created device");
                    devices.push(device_and_state);
                }
                Err(e) => {
                    tracing::warn!(topic = %topic, error = %e, "Failed to create device, skipping");
                }
            }
        }

        tracing::info!(
            discovered = devices.len(),
            "MQTT device discovery completed"
        );

        Ok(devices)
    }
}

/// Discovers Tasmota devices on an MQTT broker.
///
/// This is a convenience function that connects to a broker, discovers devices,
/// and returns both the broker connection and the discovered devices.
///
/// The returned devices share the broker's MQTT connection, which stays open as
/// long as the broker or one of its devices exists. Call
/// [`MqttBroker::disconnect`] to close it explicitly.
///
/// # Arguments
///
/// * `host` - The MQTT broker host (e.g., `192.168.1.50`)
/// * `options` - Optional discovery configuration (timeout, credentials, port)
///
/// # Returns
///
/// A tuple of `(MqttBroker, Vec<(Device, DeviceState)>)`. Devices that are offline
/// or do not answer every query needed to describe them are left out.
///
/// # Errors
///
/// Returns error if connection to the broker fails.
///
/// # Examples
///
/// ```no_run
/// use tasmor_lib::discovery::{discover_devices, DiscoveryOptions};
/// use std::time::Duration;
///
/// # async fn example() -> tasmor_lib::Result<()> {
/// // Discovery with custom options
/// let options = DiscoveryOptions::new()
///     .with_timeout(Duration::from_secs(10))
///     .with_credentials("user", "pass");
///
/// let (broker, devices) = discover_devices("192.168.1.50", Some(options)).await?;
///
/// for (device, state) in &devices {
///     println!("Found device with power state: {:?}", state.power(1));
/// }
///
/// // Use devices...
/// // When done, disconnect the broker
/// broker.disconnect().await?;
/// # Ok(())
/// # }
/// ```
pub async fn discover_devices(
    host: &str,
    options: Option<DiscoveryOptions>,
) -> Result<(MqttBroker, Vec<(Device<SharedMqttClient>, DeviceState)>), Error> {
    let options = options.unwrap_or_default();

    // Build broker connection
    let mut builder = MqttBroker::builder().host(host).port(options.port());

    if let Some((username, password)) = options.credentials() {
        builder = builder.credentials(username, password);
    }

    let broker = builder.build().await?;

    // Perform discovery
    let devices = broker.discover_devices(options.timeout()).await?;

    Ok((broker, devices))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_options_default() {
        let options = DiscoveryOptions::default();
        assert_eq!(options.timeout(), Duration::from_secs(5));
        assert!(options.credentials().is_none());
        assert_eq!(options.port(), 1883);
    }

    #[test]
    fn discovery_options_new() {
        let options = DiscoveryOptions::new();
        assert_eq!(options.timeout(), Duration::from_secs(5));
    }

    #[test]
    fn discovery_options_with_timeout() {
        let options = DiscoveryOptions::new().with_timeout(Duration::from_secs(10));
        assert_eq!(options.timeout(), Duration::from_secs(10));
    }

    #[test]
    fn discovery_options_with_credentials() {
        let options = DiscoveryOptions::new().with_credentials("user", "pass");
        assert_eq!(options.credentials(), Some(("user", "pass")));
    }

    #[test]
    fn discovery_options_with_port() {
        let options = DiscoveryOptions::new().with_port(8883);
        assert_eq!(options.port(), 8883);
    }

    #[test]
    fn discovery_options_chained() {
        let options = DiscoveryOptions::new()
            .with_timeout(Duration::from_secs(15))
            .with_credentials("mqtt_user", "mqtt_pass")
            .with_port(1884);

        assert_eq!(options.timeout(), Duration::from_secs(15));
        assert_eq!(options.credentials(), Some(("mqtt_user", "mqtt_pass")));
        assert_eq!(options.port(), 1884);
    }
}
