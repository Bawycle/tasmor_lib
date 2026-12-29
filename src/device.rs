// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! High-level device abstraction for Tasmota devices.
//!
//! This module provides a unified API for interacting with Tasmota devices
//! regardless of the underlying protocol (HTTP or MQTT).
//!
//! # Protocol Differences
//!
//! ## HTTP Devices
//!
//! HTTP devices are stateless - each command is an independent HTTP request.
//! They do not support real-time event subscriptions.
//!
//! ```no_run
//! use tasmor_lib::Device;
//!
//! # #[cfg(feature = "http")]
//! # async fn example() -> tasmor_lib::Result<()> {
//! let (device, _initial_state) = Device::http("192.168.1.100")
//!     .with_credentials("admin", "password")
//!     .build()
//!     .await?;
//!
//! device.power_on().await?;
//! # Ok(())
//! # }
//! ```
//!
//! ## MQTT Devices
//!
//! MQTT devices maintain a persistent connection through a broker and support
//! real-time event subscriptions via the [`Subscribable`](crate::subscription::Subscribable) trait.
//!
//! ```no_run
//! # #[cfg(feature = "mqtt")]
//! use tasmor_lib::MqttBroker;
//! # #[cfg(feature = "mqtt")]
//! use tasmor_lib::subscription::Subscribable;
//!
//! # #[cfg(feature = "mqtt")]
//! # async fn example() -> tasmor_lib::Result<()> {
//! let broker = MqttBroker::builder()
//!     .host("192.168.1.50")
//!     .build()
//!     .await?;
//!
//! let (device, _initial_state) = broker.device("tasmota_bedroom")
//!     .build()
//!     .await?;
//!
//! // MQTT devices support subscriptions
//! device.on_power_changed(|index, state| {
//!     println!("Power {index} is now {:?}", state);
//! });
//!
//! device.power_on().await?;
//! # Ok(())
//! # }
//! ```

#[cfg(feature = "mqtt")]
mod broker_device_builder;
#[cfg(feature = "http")]
mod http_builder;
#[cfg(feature = "mqtt")]
mod online_watcher;

// Builders are used internally (Device::http, broker.device) and returned to users.
// They're pub(crate) because users access them via return types, not direct imports.
#[cfg(feature = "mqtt")]
pub(crate) use broker_device_builder::BrokerDeviceBuilder;
#[cfg(feature = "http")]
pub(crate) use http_builder::HttpDeviceBuilder;

use std::ops::ControlFlow;
use std::sync::Arc;

use serde::Deserialize;

use crate::capabilities::Capabilities;
use crate::command::{
    ColorTemperatureCommand, Command, DimmerCommand, EnergyCommand, FadeCommand,
    FadeDurationCommand, HsbColorCommand, PowerCommand, SchemeCommand, StartupFadeCommand,
    StatusCommand, WakeupDurationCommand,
};
use crate::error::{DeviceError, Error, ProtocolError};
#[cfg(feature = "http")]
use crate::protocol::HttpClient;
use crate::protocol::{CommandResponse, Protocol};
use crate::response::{
    ColorTemperatureResponse, DimmerResponse, EnergyResponse, FadeDurationResponse, FadeResponse,
    HsbColorResponse, PowerResponse, RgbColorResponse, SchemeResponse, StartupFadeResponse,
    StatusParameters, StatusResponse, WakeupDurationResponse,
};
use crate::state::{DeviceIdentity, DeviceState, SystemInfo};
use crate::subscription::CallbackRegistry;
use crate::telemetry::TelemetryState;
use crate::types::{
    ColorTemperature, Dimmer, FadeDuration, HsbColor, PowerIndex, PowerState, RgbColor, Scheme,
    WakeupDuration,
};

/// A Tasmota device that can be controlled via HTTP or MQTT.
///
/// The `Device` struct provides a high-level API for controlling Tasmota devices,
/// abstracting away the underlying protocol details.
///
/// # Type Parameter
///
/// The type parameter `P` determines the underlying protocol:
/// - `HttpClient` for HTTP devices (no subscriptions)
/// - `SharedMqttClient` for MQTT devices (supports subscriptions)
///
/// # Thread Safety
///
/// `Device<P>` is `Send + Sync` when the protocol `P` is `Send + Sync`.
/// Both `HttpClient` and `SharedMqttClient` are `Send + Sync`, so devices can be
/// safely shared across threads and used in async contexts with Tokio.
///
/// ```
/// use tasmor_lib::Device;
///
/// fn assert_send_sync<T: Send + Sync>() {}
/// # #[cfg(feature = "http")]
/// # assert_send_sync::<Device<tasmor_lib::protocol::HttpClient>>();
/// # #[cfg(feature = "mqtt")]
/// # assert_send_sync::<Device<tasmor_lib::protocol::SharedMqttClient>>();
/// ```
///
/// # Cloning
///
/// `Device<P>` implements [`Clone`] for any protocol `P`. Cloning a device
/// creates a new handle to the **same underlying connection and callbacks**.
/// This is useful for sharing a device across multiple async tasks:
///
/// ```
/// use tasmor_lib::Device;
///
/// fn assert_clone<T: Clone>() {}
/// # #[cfg(feature = "http")]
/// # assert_clone::<Device<tasmor_lib::protocol::HttpClient>>();
/// # #[cfg(feature = "mqtt")]
/// # assert_clone::<Device<tasmor_lib::protocol::SharedMqttClient>>();
/// ```
///
/// All clones share:
/// - The same protocol connection (via `Arc`)
/// - The same callback registry (via `Arc`)
/// - The same device capabilities
///
/// This follows the pattern used by other Rust networking libraries like
/// `reqwest::Client` and `paho_mqtt::AsyncClient`.
///
/// # Creating a Device
///
/// Use [`Device::http`] for HTTP devices or [`crate::MqttBroker::device`] for MQTT devices:
///
/// ```no_run
/// use tasmor_lib::{Device, Capabilities};
///
/// # #[cfg(feature = "http")]
/// # async fn example() -> tasmor_lib::Result<()> {
/// // HTTP device with auto-detection
/// let (device, _initial_state) = Device::http("192.168.1.100")
///     .build()
///     .await?;
///
/// // HTTP device with manual capabilities
/// let (device, _initial_state) = Device::http("192.168.1.100")
///     .with_capabilities(Capabilities::rgbcct_light())
///     .build_without_probe()
///     .await?;
/// # Ok(())
/// # }
/// ```
// Note: Clone and Debug are implemented manually below to avoid requiring
// P: Clone and P: Debug bounds. Since all fields use Arc<P>, we only need
// P: Protocol. This follows the pattern used by reqwest::Client, paho_mqtt::AsyncClient.
pub struct Device<P: Protocol> {
    protocol: Arc<P>,
    capabilities: Capabilities,
    callbacks: Arc<CallbackRegistry>,
}

impl<P: Protocol> Clone for Device<P> {
    fn clone(&self) -> Self {
        Self {
            protocol: Arc::clone(&self.protocol),
            capabilities: self.capabilities.clone(),
            callbacks: Arc::clone(&self.callbacks),
        }
    }
}

impl<P: Protocol> std::fmt::Debug for Device<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}

impl<P: Protocol> Device<P> {
    /// Creates a new device with the specified protocol and capabilities.
    #[cfg(any(feature = "http", test))]
    pub(crate) fn new(protocol: P, capabilities: Capabilities) -> Self {
        Self::with_callbacks(protocol, capabilities, Arc::new(CallbackRegistry::new()))
    }

    /// Creates a new device whose events are dispatched to an existing registry.
    pub(crate) fn with_callbacks(
        protocol: P,
        capabilities: Capabilities,
        callbacks: Arc<CallbackRegistry>,
    ) -> Self {
        Self {
            protocol: Arc::new(protocol),
            capabilities,
            callbacks,
        }
    }

    /// Returns the device capabilities.
    #[must_use]
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Sends a command to the device.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn send_command<C: Command + Sync>(
        &self,
        command: &C,
    ) -> Result<CommandResponse, Error> {
        self.protocol
            .send_command(command)
            .await
            .map_err(Error::Protocol)
    }

    // ========== Power Control ==========

    /// Turns on the first relay (POWER1).
    ///
    /// For multi-relay devices, use [`power_on_index`](Self::power_on_index) to
    /// control a specific relay.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if:
    /// - The device is unreachable (connection timeout, DNS failure)
    /// - The device returns an invalid response
    /// - For MQTT: the broker connection is lost
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Device;
    ///
    /// # #[cfg(feature = "http")]
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let (device, _) = Device::http("192.168.1.100").build().await?;
    ///
    /// // Turn on the device
    /// let response = device.power_on().await?;
    /// println!("Power state: {:?}", response.first_power_state()?);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn power_on(&self) -> Result<PowerResponse, Error> {
        self.power_on_index(PowerIndex::one()).await
    }

    /// Turns on a specific relay by index.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    pub async fn power_on_index(&self, index: PowerIndex) -> Result<PowerResponse, Error> {
        self.set_power(index, PowerState::On).await
    }

    /// Turns off the first relay (POWER1).
    ///
    /// For multi-relay devices, use [`power_off_index`](Self::power_off_index) to
    /// control a specific relay.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if:
    /// - The device is unreachable (connection timeout, DNS failure)
    /// - The device returns an invalid response
    /// - For MQTT: the broker connection is lost
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Device;
    ///
    /// # #[cfg(feature = "http")]
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let (device, _) = Device::http("192.168.1.100").build().await?;
    ///
    /// // Turn off the device
    /// device.power_off().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn power_off(&self) -> Result<PowerResponse, Error> {
        self.power_off_index(PowerIndex::one()).await
    }

    /// Turns off a specific relay by index.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    pub async fn power_off_index(&self, index: PowerIndex) -> Result<PowerResponse, Error> {
        self.set_power(index, PowerState::Off).await
    }

    /// Toggles the first relay (POWER1).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Device;
    ///
    /// # #[cfg(feature = "http")]
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let (device, _) = Device::http("192.168.1.100").build().await?;
    ///
    /// // Toggle the device
    /// let response = device.power_toggle().await?;
    /// println!("Power is now: {:?}", response.first_power_state()?);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn power_toggle(&self) -> Result<PowerResponse, Error> {
        self.power_toggle_index(PowerIndex::one()).await
    }

    /// Toggles a specific relay by index.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    pub async fn power_toggle_index(&self, index: PowerIndex) -> Result<PowerResponse, Error> {
        let cmd = PowerCommand::Toggle { index };
        let response = self.send_command(&cmd).await?;
        let parsed: PowerResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_power_response(&parsed);

        Ok(parsed)
    }

    /// Sets the power state of a specific relay.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn set_power(
        &self,
        index: PowerIndex,
        state: PowerState,
    ) -> Result<PowerResponse, Error> {
        let cmd = PowerCommand::Set { index, state };
        let response = self.send_command(&cmd).await?;
        let parsed: PowerResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_power_response(&parsed);

        Ok(parsed)
    }

    /// Gets the current power state.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_power(&self) -> Result<PowerResponse, Error> {
        self.get_power_index(PowerIndex::one()).await
    }

    /// Gets the power state of a specific relay.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_power_index(&self, index: PowerIndex) -> Result<PowerResponse, Error> {
        let cmd = PowerCommand::Get { index };
        let response = self.send_command(&cmd).await?;
        let parsed: PowerResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_power_response(&parsed);

        Ok(parsed)
    }

    /// Dispatches power state changes from a response to callbacks.
    fn apply_power_response(&self, response: &PowerResponse) {
        for idx in 1..=8 {
            if let Ok(Some(power_state)) = response.power_state(idx) {
                let change = crate::state::StateChange::power(idx, power_state);
                self.callbacks.dispatch(&change);
            }
        }
    }

    // ========== Status ==========

    /// Gets the full device status.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn status(&self) -> Result<StatusResponse, Error> {
        let cmd = StatusCommand::all();
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Gets the abbreviated device status.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn status_abbreviated(&self) -> Result<StatusResponse, Error> {
        let cmd = StatusCommand::abbreviated();
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    // ========== Dimmer ==========

    /// Sets the dimmer level (brightness) for dimmable lights.
    ///
    /// The dimmer value must be between 0 and 100. Use the [`Dimmer`] type
    /// to ensure valid values at compile time.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Device`] with [`DeviceError::UnsupportedCapability`] if
    /// the device doesn't support dimming (check with
    /// [`capabilities().supports_dimmer_control()`](Capabilities::supports_dimmer_control)).
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    ///
    /// Returns [`Error::Parse`] if the device response cannot be parsed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::{Device, Dimmer};
    ///
    /// # #[cfg(feature = "http")]
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let (device, _) = Device::http("192.168.1.100").build().await?;
    ///
    /// // Set brightness to 75%
    /// let dimmer = Dimmer::new(75)?;
    /// let response = device.set_dimmer(dimmer).await?;
    /// println!("Dimmer set to {}%", response.dimmer());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`DeviceError::UnsupportedCapability`]: crate::error::DeviceError::UnsupportedCapability
    pub async fn set_dimmer(&self, value: Dimmer) -> Result<DimmerResponse, Error> {
        self.check_capability("dimmer", self.capabilities.supports_dimmer_control())?;
        let cmd = DimmerCommand::Set(value);
        let response = self.send_command(&cmd).await?;
        let parsed: DimmerResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_dimmer_response(&parsed);

        Ok(parsed)
    }

    /// Gets the current dimmer level.
    ///
    /// This is a **point-in-time query** that fetches the current dimmer value
    /// from the device. For continuous monitoring, use MQTT subscriptions via
    /// [`on_dimmer_changed`](crate::subscription::Subscribable::on_dimmer_changed).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Device`] with [`DeviceError::UnsupportedCapability`] if
    /// the device doesn't support dimming.
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    ///
    /// [`DeviceError::UnsupportedCapability`]: crate::error::DeviceError::UnsupportedCapability
    pub async fn get_dimmer(&self) -> Result<DimmerResponse, Error> {
        self.check_capability("dimmer", self.capabilities.supports_dimmer_control())?;
        let cmd = DimmerCommand::Get;
        let response = self.send_command(&cmd).await?;
        let parsed: DimmerResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_dimmer_response(&parsed);

        Ok(parsed)
    }

    /// Dispatches dimmer state changes from a response to callbacks.
    fn apply_dimmer_response(&self, response: &DimmerResponse) {
        if let Ok(dimmer) = Dimmer::new(response.dimmer()) {
            let change = crate::state::StateChange::dimmer(dimmer);
            self.callbacks.dispatch(&change);
        }

        if let Ok(Some(power)) = response.power_state() {
            let change = crate::state::StateChange::power(1, power);
            self.callbacks.dispatch(&change);
        }
    }

    // ========== Color Temperature ==========

    /// Sets the color temperature.
    ///
    /// Returns a typed response including the new color temperature and power state.
    ///
    /// # Errors
    ///
    /// Returns error if the device doesn't support color temperature or the command fails.
    pub async fn set_color_temperature(
        &self,
        value: ColorTemperature,
    ) -> Result<ColorTemperatureResponse, Error> {
        self.check_capability(
            "color temperature",
            self.capabilities.supports_color_temperature_control(),
        )?;
        let cmd = ColorTemperatureCommand::Set(value);
        let response = self.send_command(&cmd).await?;
        let parsed: ColorTemperatureResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_color_temperature_response(&parsed);

        Ok(parsed)
    }

    /// Gets the current color temperature.
    ///
    /// Returns a typed response including the current color temperature and power state.
    ///
    /// # Errors
    ///
    /// Returns error if the device doesn't support color temperature or the command fails.
    pub async fn get_color_temperature(&self) -> Result<ColorTemperatureResponse, Error> {
        self.check_capability(
            "color temperature",
            self.capabilities.supports_color_temperature_control(),
        )?;
        let cmd = ColorTemperatureCommand::Get;
        let response = self.send_command(&cmd).await?;
        let parsed: ColorTemperatureResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_color_temperature_response(&parsed);

        Ok(parsed)
    }

    /// Dispatches color temperature state changes from a response to callbacks.
    fn apply_color_temperature_response(&self, response: &ColorTemperatureResponse) {
        if let Ok(ct) = ColorTemperature::new(response.color_temperature()) {
            let change = crate::state::StateChange::color_temperature(ct);
            self.callbacks.dispatch(&change);
        }

        if let Ok(Some(power)) = response.power_state() {
            let change = crate::state::StateChange::power(1, power);
            self.callbacks.dispatch(&change);
        }
    }

    // ========== HSB Color ==========

    /// Sets the HSB color.
    ///
    /// Returns a typed response including the new HSB color, dimmer level, and power state.
    ///
    /// # Errors
    ///
    /// Returns error if the device doesn't support RGB or the command fails.
    pub async fn set_hsb_color(&self, color: HsbColor) -> Result<HsbColorResponse, Error> {
        self.check_capability("RGB color", self.capabilities.supports_rgb_control())?;
        let cmd = HsbColorCommand::Set(color);
        let response = self.send_command(&cmd).await?;
        let parsed: HsbColorResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_hsb_color_response(&parsed);

        Ok(parsed)
    }

    /// Gets the current HSB color.
    ///
    /// Returns a typed response including the current HSB color, dimmer level, and power state.
    ///
    /// # Errors
    ///
    /// Returns error if the device doesn't support RGB or the command fails.
    pub async fn get_hsb_color(&self) -> Result<HsbColorResponse, Error> {
        self.check_capability("RGB color", self.capabilities.supports_rgb_control())?;
        let cmd = HsbColorCommand::Get;
        let response = self.send_command(&cmd).await?;
        let parsed: HsbColorResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_hsb_color_response(&parsed);

        Ok(parsed)
    }

    /// Dispatches HSB color state changes from a response to callbacks.
    fn apply_hsb_color_response(&self, response: &HsbColorResponse) {
        if let Ok(color) = response.hsb_color() {
            let change = crate::state::StateChange::hsb_color(color);
            self.callbacks.dispatch(&change);
        }

        if let Some(dimmer_value) = response.dimmer()
            && let Ok(dimmer) = Dimmer::new(dimmer_value)
        {
            let change = crate::state::StateChange::dimmer(dimmer);
            self.callbacks.dispatch(&change);
        }

        if let Ok(Some(power)) = response.power_state() {
            let change = crate::state::StateChange::power(1, power);
            self.callbacks.dispatch(&change);
        }
    }

    // ========== RGB Color ==========

    /// Sets the RGB color.
    ///
    /// This is a convenience method that converts the RGB color to HSB internally
    /// and sends an `HSBColor` command to the device. The response contains both
    /// the RGB and HSB representations.
    ///
    /// # Errors
    ///
    /// Returns error if the device doesn't support RGB or the command fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::RgbColor;
    ///
    /// # async fn example(device: &tasmor_lib::Device<impl tasmor_lib::protocol::Protocol>) -> tasmor_lib::Result<()> {
    /// // Set color using hex string
    /// let color = RgbColor::from_hex("#FF5733")?;
    /// let response = device.set_rgb_color(color).await?;
    /// println!("Color set to: {}", response.to_hex_with_hash());
    /// # Ok(())
    /// # }
    /// ```
    pub async fn set_rgb_color(&self, color: RgbColor) -> Result<RgbColorResponse, Error> {
        self.check_capability("RGB color", self.capabilities.supports_rgb_control())?;

        // Convert RGB to HSB and send the command
        let hsb = color.to_hsb();
        let cmd = HsbColorCommand::Set(hsb);
        let response = self.send_command(&cmd).await?;
        let hsb_response: HsbColorResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        self.apply_hsb_color_response(&hsb_response);

        // Create RGB response preserving the original RGB value
        let returned_hsb = hsb_response.hsb_color().unwrap_or(hsb);
        Ok(RgbColorResponse::new(color, returned_hsb))
    }

    // ========== Scheme ==========

    /// Sets the light scheme/effect.
    ///
    /// Tasmota supports several built-in light schemes:
    /// - 0: Single (fixed color, default)
    /// - 1: Wakeup (gradual brightness increase, uses [`WakeupDuration`])
    /// - 2: Cycle Up (color cycling with increasing brightness)
    /// - 3: Cycle Down (color cycling with decreasing brightness)
    /// - 4: Random (random color changes)
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Scheme;
    ///
    /// # async fn example(device: &tasmor_lib::Device<impl tasmor_lib::protocol::Protocol>) -> tasmor_lib::Result<()> {
    /// // Set wakeup scheme
    /// device.set_scheme(Scheme::WAKEUP).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn set_scheme(&self, scheme: Scheme) -> Result<SchemeResponse, Error> {
        let cmd = SchemeCommand::Set(scheme);
        let response = self.send_command(&cmd).await?;
        let parsed: SchemeResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        if let Ok(s) = parsed.scheme() {
            let change = crate::state::StateChange::scheme(s);
            self.callbacks.dispatch(&change);
        }

        Ok(parsed)
    }

    /// Gets the current light scheme.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_scheme(&self) -> Result<SchemeResponse, Error> {
        let cmd = SchemeCommand::Get;
        let response = self.send_command(&cmd).await?;
        let parsed: SchemeResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        if let Ok(s) = parsed.scheme() {
            let change = crate::state::StateChange::scheme(s);
            self.callbacks.dispatch(&change);
        }

        Ok(parsed)
    }

    // ========== Wakeup Duration ==========

    /// Sets the wakeup duration.
    ///
    /// The wakeup duration controls how long Scheme 1 (Wakeup) takes to
    /// gradually increase brightness from 0 to the current dimmer level.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use std::time::Duration;
    /// use tasmor_lib::WakeupDuration;
    ///
    /// # async fn example(device: &tasmor_lib::Device<impl tasmor_lib::protocol::Protocol>) -> tasmor_lib::Result<()> {
    /// // Set wakeup duration to 5 minutes
    /// let duration = WakeupDuration::new(Duration::from_secs(300))?;
    /// device.set_wakeup_duration(duration).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn set_wakeup_duration(
        &self,
        duration: WakeupDuration,
    ) -> Result<WakeupDurationResponse, Error> {
        let cmd = WakeupDurationCommand::Set(duration);
        let response = self.send_command(&cmd).await?;
        let parsed: WakeupDurationResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        if let Ok(d) = parsed.duration() {
            let change = crate::state::StateChange::wakeup_duration(d);
            self.callbacks.dispatch(&change);
        }

        Ok(parsed)
    }

    /// Gets the current wakeup duration.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_wakeup_duration(&self) -> Result<WakeupDurationResponse, Error> {
        let cmd = WakeupDurationCommand::Get;
        let response = self.send_command(&cmd).await?;
        let parsed: WakeupDurationResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes
        if let Ok(d) = parsed.duration() {
            let change = crate::state::StateChange::wakeup_duration(d);
            self.callbacks.dispatch(&change);
        }

        Ok(parsed)
    }

    // ========== Fade ==========

    /// Enables fade transitions.
    ///
    /// Returns a typed response indicating whether fade is now enabled.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn enable_fade(&self) -> Result<FadeResponse, Error> {
        let cmd = FadeCommand::Enable;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Disables fade transitions.
    ///
    /// Returns a typed response indicating whether fade is now disabled.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn disable_fade(&self) -> Result<FadeResponse, Error> {
        let cmd = FadeCommand::Disable;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Gets the current fade setting.
    ///
    /// Returns a typed response indicating whether fade is enabled.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_fade(&self) -> Result<FadeResponse, Error> {
        let cmd = FadeCommand::Get;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Sets the fade transition duration.
    ///
    /// Returns a typed response with the new duration value.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn set_fade_duration(
        &self,
        duration: FadeDuration,
    ) -> Result<FadeDurationResponse, Error> {
        let cmd = FadeDurationCommand::Set(duration);
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Gets the current fade duration setting.
    ///
    /// Returns a typed response with the current duration value.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_fade_duration(&self) -> Result<FadeDurationResponse, Error> {
        let cmd = FadeDurationCommand::Get;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Enables fade at startup.
    ///
    /// Returns a typed response indicating whether startup fade is now enabled.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn enable_fade_at_startup(&self) -> Result<StartupFadeResponse, Error> {
        let cmd = StartupFadeCommand::Enable;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Disables fade at startup.
    ///
    /// Returns a typed response indicating whether startup fade is now disabled.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn disable_fade_at_startup(&self) -> Result<StartupFadeResponse, Error> {
        let cmd = StartupFadeCommand::Disable;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Gets the current fade at startup setting.
    ///
    /// Returns a typed response indicating whether startup fade is enabled.
    ///
    /// # Errors
    ///
    /// Returns error if the command fails.
    pub async fn get_fade_at_startup(&self) -> Result<StartupFadeResponse, Error> {
        let cmd = StartupFadeCommand::Get;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    // ========== Energy Monitoring ==========

    /// Gets energy monitoring data (voltage, current, power consumption).
    ///
    /// Returns comprehensive energy data including instantaneous readings and
    /// accumulated totals. Only available on devices with energy monitoring
    /// capabilities (e.g., smart plugs with power metering).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Device`] with [`DeviceError::UnsupportedCapability`] if
    /// the device doesn't support energy monitoring (check with
    /// [`capabilities().supports_energy_monitoring()`](Capabilities::supports_energy_monitoring)).
    ///
    /// Returns [`Error::Protocol`] if the device is unreachable or returns an invalid response.
    ///
    /// Returns [`Error::Parse`] if the device response cannot be parsed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Device;
    ///
    /// # #[cfg(feature = "http")]
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let (device, _) = Device::http("192.168.1.100").build().await?;
    ///
    /// if device.capabilities().supports_energy_monitoring() {
    ///     let response = device.energy().await?;
    ///     if let Some(energy) = response.energy() {
    ///         println!("Power: {} W", energy.power);
    ///         println!("Voltage: {} V", energy.voltage);
    ///         println!("Today: {} kWh", energy.today);
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// [`DeviceError::UnsupportedCapability`]: crate::error::DeviceError::UnsupportedCapability
    pub async fn energy(&self) -> Result<EnergyResponse, Error> {
        self.check_capability(
            "energy monitoring",
            self.capabilities.supports_energy_monitoring(),
        )?;
        let cmd = EnergyCommand::Get;
        let response = self.send_command(&cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    /// Resets the total energy counter to zero and returns the updated energy data.
    ///
    /// This resets both the total energy value and the `TotalStartTime` to the current time,
    /// then queries the device to return the updated energy data.
    ///
    /// # Errors
    ///
    /// Returns error if the device doesn't support energy monitoring or the command fails.
    pub async fn reset_energy_total(&self) -> Result<EnergyResponse, Error> {
        self.check_capability(
            "energy monitoring",
            self.capabilities.supports_energy_monitoring(),
        )?;

        // Send the reset command
        let cmd = EnergyCommand::ResetTotal;
        self.send_command(&cmd).await?;

        // Query and return the updated energy data
        let query_cmd = EnergyCommand::Get;
        let response = self.send_command(&query_cmd).await?;
        response.parse().map_err(Error::Parse)
    }

    // ========== Routines ==========

    /// Runs a routine of actions atomically.
    ///
    /// Uses Tasmota's `Backlog0` functionality to execute multiple actions
    /// sequentially without inter-action delays (unless explicit delays are
    /// added to the routine).
    ///
    /// # Capability Checking
    ///
    /// This method does **not** automatically validate that all actions in the
    /// routine are supported by the device's capabilities. When building
    /// routines with actions that require specific capabilities (like dimmer
    /// or color control), ensure the device supports them by checking
    /// [`capabilities()`](Self::capabilities) beforehand.
    ///
    /// # Callback Dispatch
    ///
    /// After successful execution, state change callbacks are dispatched based
    /// on the response fields. The following field types trigger callbacks:
    /// - `POWER`, `POWER1`-`POWER8` → power callbacks
    /// - `Dimmer` → dimmer callbacks
    /// - `HSBColor` → color callbacks
    /// - `CT` → color temperature callbacks
    ///
    /// # Errors
    ///
    /// Returns error if the routine fails to execute or the response cannot
    /// be parsed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::{Device, command::Routine};
    /// use tasmor_lib::types::{PowerIndex, Dimmer};
    /// use std::time::Duration;
    ///
    /// # async fn example(device: &Device<impl tasmor_lib::protocol::Protocol>) -> tasmor_lib::Result<()> {
    /// // Build a wake-up routine
    /// let routine = Routine::builder()
    ///     .power_on(PowerIndex::one())
    ///     .set_dimmer(Dimmer::new(10)?)
    ///     .delay(Duration::from_secs(2))
    ///     .set_dimmer(Dimmer::new(50)?)
    ///     .delay(Duration::from_secs(2))
    ///     .set_dimmer(Dimmer::new(100)?)
    ///     .build()?;
    ///
    /// // Run the routine
    /// let response = device.run(&routine).await?;
    ///
    /// // Check specific fields from the combined response
    /// if let Ok(dimmer) = response.get_as::<u8>("Dimmer") {
    ///     println!("Final dimmer level: {}", dimmer);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn run(
        &self,
        routine: &crate::command::Routine,
    ) -> Result<crate::response::RoutineResponse, Error> {
        let backlog_cmd = routine.to_backlog_command();
        tracing::debug!(
            steps = routine.len(),
            raw = %backlog_cmd,
            "Running routine"
        );

        let response = self
            .protocol
            .send_raw(&backlog_cmd)
            .await
            .map_err(Error::Protocol)?;

        let parsed: crate::response::RoutineResponse = response.parse().map_err(Error::Parse)?;

        // Dispatch callbacks for state changes detected in the response
        self.apply_routine_response(&parsed);

        Ok(parsed)
    }

    /// Dispatches state change callbacks based on routine response fields.
    fn apply_routine_response(&self, response: &crate::response::RoutineResponse) {
        // Parse power states: POWER, POWER1-POWER8
        for idx in 1..=8u8 {
            let keys = if idx == 1 {
                vec!["POWER".to_string(), "POWER1".to_string()]
            } else {
                vec![format!("POWER{idx}")]
            };

            for key in keys {
                if let Some(state_str) = response.try_get_as::<String>(&key)
                    && let Ok(state) = state_str.parse::<PowerState>()
                {
                    let change = crate::state::StateChange::power(idx, state);
                    self.callbacks.dispatch(&change);
                    break; // Found state for this index, no need to check other keys
                }
            }
        }

        // Parse dimmer if present
        if let Some(dimmer_value) = response.try_get_as::<u8>("Dimmer")
            && let Ok(dimmer) = Dimmer::new(dimmer_value)
        {
            let change = crate::state::StateChange::dimmer(dimmer);
            self.callbacks.dispatch(&change);
        }

        // Parse HSBColor if present (format: "hue,sat,bri")
        if let Some(hsb_str) = response.try_get_as::<String>("HSBColor") {
            // Parse HSB string in format "hue,sat,bri"
            let parts: Vec<&str> = hsb_str.split(',').map(str::trim).collect();
            if parts.len() == 3 {
                if let (Ok(h), Ok(s), Ok(b)) = (
                    parts[0].parse::<u16>(),
                    parts[1].parse::<u8>(),
                    parts[2].parse::<u8>(),
                ) {
                    if let Ok(color) = HsbColor::new(h, s, b) {
                        let change = crate::state::StateChange::hsb_color(color);
                        self.callbacks.dispatch(&change);
                    } else {
                        tracing::warn!(value = %hsb_str, "HSBColor values out of range in sequence response");
                    }
                } else {
                    tracing::warn!(value = %hsb_str, "Failed to parse HSBColor components in sequence response");
                }
            } else {
                tracing::warn!(value = %hsb_str, "Invalid HSBColor format in sequence response (expected 3 parts)");
            }
        }

        // Parse CT (color temperature) if present
        if let Some(ct_value) = response.try_get_as::<u16>("CT")
            && let Ok(ct) = ColorTemperature::new(ct_value)
        {
            let change = crate::state::StateChange::color_temperature(ct);
            self.callbacks.dispatch(&change);
        }

        // Parse Scheme if present
        if let Some(scheme_value) = response.try_get_as::<u8>("Scheme")
            && let Ok(scheme) = Scheme::new(scheme_value)
        {
            let change = crate::state::StateChange::scheme(scheme);
            self.callbacks.dispatch(&change);
        }
    }

    // ========== Initial State Query ==========

    /// Queries the device for its complete current state.
    ///
    /// This method queries **all** supported capabilities and returns a complete
    /// [`DeviceState`] with current values. It's called automatically by the
    /// device builders to provide initial state.
    ///
    /// # `query_state()` vs `get_*` Methods
    ///
    /// | Method | Use Case |
    /// |--------|----------|
    /// | `query_state()` | Get full device state (all capabilities at once) |
    /// | `get_power()`, `get_dimmer()`, etc. | Get a single specific value |
    ///
    /// Use `query_state()` when you need a complete snapshot of the device.
    /// Use individual `get_*` methods when you only need one specific value
    /// and want to minimize network traffic.
    ///
    /// # System Info
    ///
    /// The returned state includes system info (`wifi_rssi`, `heap`) from the
    /// Status response. For HTTP devices, uptime is parsed from the
    /// `StatusPRM.Uptime` string. For MQTT devices, uptime can also come
    /// from telemetry messages. Use [`crate::state::SystemInfo::uptime()`] to get the
    /// uptime as a [`std::time::Duration`].
    ///
    /// # Partial State
    ///
    /// A value the device refuses to give is absent from the returned state. The
    /// query stops at the first timeout, and returns the values obtained so far:
    /// a device that stops answering is not waited for again and again.
    ///
    /// # Errors
    ///
    /// Returns the first error if the device answered nothing.
    pub async fn query_state(&self) -> Result<DeviceState, Error> {
        tracing::debug!(
            energy_monitoring = self.capabilities.supports_energy_monitoring(),
            dimmer = self.capabilities.supports_dimmer_control(),
            rgb = self.capabilities.supports_rgb_control(),
            cct = self.capabilities.supports_color_temperature_control(),
            "Querying device state"
        );

        let mut state = DeviceState::new();
        let mut query = StateQuery::default();
        // Breaks at the first timeout. The values obtained until then are kept.
        let _ = self.query_values(&mut state, &mut query).await;
        query.finish()?;
        Ok(state)
    }

    async fn query_values(
        &self,
        state: &mut DeviceState,
        query: &mut StateQuery,
    ) -> ControlFlow<()> {
        if let Some(response) = query.record("power", self.get_power().await)?
            && let Ok(power) = response.first_power_state()
        {
            state.set_power(1, power);
        }

        if self.capabilities.supports_dimmer_control()
            && let Some(response) = query.record("dimmer", self.get_dimmer().await)?
            && let Ok(dimmer) = Dimmer::new(response.dimmer())
        {
            state.set_dimmer(dimmer);
        }

        if self.capabilities.supports_color_temperature_control()
            && let Some(response) =
                query.record("color temperature", self.get_color_temperature().await)?
            && let Ok(ct) = ColorTemperature::new(response.color_temperature())
        {
            state.set_color_temperature(ct);
        }

        if self.capabilities.supports_rgb_control()
            && let Some(response) = query.record("HSB color", self.get_hsb_color().await)?
            && let Ok(hsb) = response.hsb_color()
        {
            state.set_hsb_color(hsb);
        }

        if self.capabilities.supports_energy_monitoring()
            && let Some(response) = query.record("energy", self.energy().await)?
        {
            apply_energy(state, &response);
        }

        // Fade is a light feature, available with the dimmer
        if self.capabilities.supports_dimmer_control() {
            if let Some(response) = query.record("fade", self.get_fade().await)?
                && let Ok(enabled) = response.is_enabled()
            {
                state.set_fade_enabled(enabled);
            }
            if let Some(response) = query.record("fade duration", self.get_fade_duration().await)?
                && let Ok(duration) = response.duration()
            {
                state.set_fade_duration(duration);
            }
        }

        if let Some(response) = query.record("status", self.status().await)? {
            apply_status(state, &response);
        }

        ControlFlow::Continue(())
    }

    // ========== Helpers ==========

    /// Checks if a capability is supported.
    // Uses &self for method call syntax consistency, even though it only needs the parameters.
    #[allow(clippy::unused_self)]
    fn check_capability(&self, name: &str, supported: bool) -> Result<(), Error> {
        if supported {
            Ok(())
        } else {
            Err(Error::Device(DeviceError::UnsupportedCapability {
                capability: name.to_string(),
            }))
        }
    }
}

// ========== State Query ==========

/// Outcome of the commands sent to query the state of a device.
#[derive(Default)]
struct StateQuery {
    /// Whether the device answered at least one command.
    answered: bool,
    first_error: Option<Error>,
}

impl StateQuery {
    /// Records the result of a command and returns its response, if usable.
    ///
    /// Breaks on a timeout: the next commands would most likely time out too.
    fn record<T>(
        &mut self,
        value: &'static str,
        result: Result<T, Error>,
    ) -> ControlFlow<(), Option<T>> {
        let error = match result {
            Ok(response) => {
                self.answered = true;
                return ControlFlow::Continue(Some(response));
            }
            Err(error) => error,
        };
        tracing::debug!(value, error = %error, "Failed to query a value");

        // An answer that cannot be parsed is still an answer.
        self.answered |= matches!(error, Error::Parse(_));
        let is_timeout = matches!(error, Error::Protocol(ProtocolError::Timeout(_)));
        self.first_error.get_or_insert(error);
        if is_timeout {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(None)
        }
    }

    /// Returns the first error if the device answered nothing.
    fn finish(self) -> Result<(), Error> {
        match self.first_error {
            Some(error) if !self.answered => Err(error),
            _ => Ok(()),
        }
    }
}

/// Copies energy readings to the device state.
fn apply_energy(state: &mut DeviceState, response: &EnergyResponse) {
    let Some(energy) = response.energy() else {
        return;
    };
    state.set_power_consumption(energy.power);
    state.set_voltage(energy.voltage);
    state.set_current(energy.current);
    state.set_energy_today(energy.today);
    state.set_energy_yesterday(energy.yesterday);
    state.set_energy_total(energy.total);
    state.set_apparent_power(energy.apparent_power);
    state.set_reactive_power(energy.reactive_power);
    state.set_power_factor(energy.factor);
    if let Some(start_time) = &energy.total_start_time {
        state.set_total_start_time(start_time.clone());
    }
}

/// Copies the runtime state, system information and identity to the device state.
fn apply_status(state: &mut DeviceState, status: &StatusResponse) {
    // Same content as periodic telemetry, with every relay
    if let Some(runtime) = &status.sensor_status
        && let Ok(runtime) = TelemetryState::deserialize(runtime)
    {
        for (index, power) in runtime.all_power_states() {
            state.set_power(index, power);
        }
    }

    let mut system_info = SystemInfo::new();
    if let Some(uptime) = status
        .status_prm
        .as_ref()
        .and_then(StatusParameters::uptime)
    {
        system_info = system_info.with_uptime(uptime);
    }
    if let Some(memory) = &status.memory {
        system_info = system_info.with_heap(memory.heap);
    }
    if let Some(network) = &status.network {
        system_info = system_info.with_wifi_rssi(network.rssi);
    }
    if !system_info.is_empty() {
        state.set_system_info(system_info);
    }

    // Empty strings are normalized to absent fields
    let mut identity = DeviceIdentity::new();
    if let Some(version) = status.firmware_version().filter(|s| !s.is_empty()) {
        identity = identity.with_firmware_version(version);
    }
    if let Some(name) = status.device_name().filter(|s| !s.is_empty()) {
        identity = identity.with_device_name(name);
    }
    if !identity.is_empty() {
        state.set_identity(identity);
    }
}

// ========== HTTP Device Entry Point ==========

#[cfg(feature = "http")]
impl Device<HttpClient> {
    /// Creates a builder for an HTTP-based device from a host string.
    ///
    /// This is a convenience method equivalent to `Device::http_config(HttpConfig::new(host))`.
    ///
    /// # Arguments
    ///
    /// * `host` - The hostname or IP address of the Tasmota device
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Device;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let device = Device::http("192.168.1.100")
    ///     .build()
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn http(host: impl Into<String>) -> HttpDeviceBuilder {
        HttpDeviceBuilder::new(crate::protocol::HttpConfig::new(host))
    }

    /// Creates a builder for an HTTP-based device from an `HttpConfig`.
    ///
    /// Use this when you need to configure advanced options like port, HTTPS,
    /// or credentials at the configuration level.
    ///
    /// # Arguments
    ///
    /// * `config` - HTTP configuration including host, port, and credentials
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::Device;
    /// use tasmor_lib::protocol::HttpConfig;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let config = HttpConfig::new("192.168.1.100")
    ///     .with_port(8080)
    ///     .with_credentials("admin", "password");
    ///
    /// let device = Device::http_config(config)
    ///     .build()
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn http_config(config: crate::protocol::HttpConfig) -> HttpDeviceBuilder {
        HttpDeviceBuilder::new(config)
    }
}

// ========== MQTT Device Subscriptions ==========

#[cfg(feature = "mqtt")]
use crate::protocol::SharedMqttClient;
#[cfg(feature = "mqtt")]
use crate::state::StateChange;
#[cfg(feature = "mqtt")]
use crate::subscription::{EnergyData, Subscribable, SubscriptionId};

/// Time left to a device between its "Online" message and the first query.
///
/// Tasmota announces itself just before subscribing to its command topics, so a
/// command sent immediately could be lost.
#[cfg(feature = "mqtt")]
const ONLINE_SETTLE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

#[cfg(feature = "mqtt")]
impl Device<SharedMqttClient> {
    /// Starts the task that calls `on_connected` callbacks when the device
    /// announces itself.
    ///
    /// The task keeps neither the device nor its topic: both can be dropped, and
    /// the topic followed again, even while the task is querying the state.
    ///
    /// # Panics
    ///
    /// Panics if called outside a Tokio runtime.
    pub(crate) fn watch_availability(&self) {
        let channel = self.protocol.command_channel();
        let callbacks = Arc::downgrade(&self.callbacks);
        let capabilities = self.capabilities.clone();

        let query_state = {
            let callbacks = callbacks.clone();
            move || {
                let channel = channel.clone();
                let callbacks = callbacks.clone();
                let capabilities = capabilities.clone();
                async move {
                    tokio::time::sleep(ONLINE_SETTLE_DELAY).await;
                    let device = Self::with_callbacks(
                        SharedMqttClient::borrowing(channel.upgrade()?),
                        capabilities,
                        callbacks.upgrade()?,
                    );
                    let result = device.query_state().await;
                    (!device.protocol.is_disconnected()).then_some(result)
                }
            }
        };
        tokio::spawn(online_watcher::notify_when_online(
            self.callbacks.watch_availability(),
            callbacks,
            query_state,
        ));
    }

    /// Disconnects and cleans up MQTT subscriptions.
    ///
    /// *Requires the `mqtt` feature. Not available on HTTP devices.*
    ///
    /// This unsubscribes from device topics on the broker. The shared
    /// broker connection remains open for other devices. The topic can then be
    /// followed by a new device.
    ///
    /// Dropping the last clone of a device has the same effect. Call this method
    /// if one of the device's own callbacks holds a clone of the device: such a
    /// device is never dropped.
    ///
    /// This method is idempotent - calling it multiple times is safe.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::MqttBroker;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let broker = MqttBroker::builder()
    ///     .host("192.168.1.50")
    ///     .build()
    ///     .await?;
    ///
    /// let (device, _) = broker.device("tasmota").build().await?;
    ///
    /// device.power_on().await?;
    ///
    /// // Clean disconnect when done
    /// device.disconnect().await;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn disconnect(&self) {
        self.protocol.disconnect().await;
    }

    /// Returns whether this device has been disconnected.
    ///
    /// *Requires the `mqtt` feature. Not available on HTTP devices.*
    #[must_use]
    pub fn is_disconnected(&self) -> bool {
        self.protocol.is_disconnected()
    }

    /// Returns the MQTT topic for this device.
    ///
    /// *Requires the `mqtt` feature. Not available on HTTP devices.*
    ///
    /// This is the base topic used for all MQTT communication with the device.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::MqttBroker;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// let broker = MqttBroker::builder()
    ///     .host("192.168.1.50")
    ///     .build()
    ///     .await?;
    ///
    /// let (device, _) = broker.device("tasmota_bulb").build().await?;
    ///
    /// assert_eq!(device.topic(), "tasmota_bulb");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn topic(&self) -> &str {
        self.protocol.topic()
    }
}

#[cfg(feature = "mqtt")]
impl Subscribable for Device<SharedMqttClient> {
    fn on_power_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(u8, PowerState) + Send + Sync + 'static,
    {
        self.callbacks.on_power_changed(callback)
    }

    fn on_dimmer_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(Dimmer) + Send + Sync + 'static,
    {
        self.callbacks.on_dimmer_changed(callback)
    }

    fn on_color_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(HsbColor) + Send + Sync + 'static,
    {
        self.callbacks.on_hsb_color_changed(callback)
    }

    fn on_color_temp_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(ColorTemperature) + Send + Sync + 'static,
    {
        self.callbacks.on_color_temp_changed(callback)
    }

    fn on_scheme_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(Scheme) + Send + Sync + 'static,
    {
        self.callbacks.on_scheme_changed(callback)
    }

    fn on_energy_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(EnergyData) + Send + Sync + 'static,
    {
        self.callbacks.on_energy_changed(callback)
    }

    fn on_connected<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(&DeviceState) + Send + Sync + 'static,
    {
        self.callbacks.on_connected(callback)
    }

    fn on_disconnected<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.callbacks.on_disconnected(callback)
    }

    fn on_reconnected<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn() + Send + Sync + 'static,
    {
        self.callbacks.on_reconnected(callback)
    }

    fn on_state_changed<F>(&self, callback: F) -> SubscriptionId
    where
        F: Fn(&StateChange) + Send + Sync + 'static,
    {
        self.callbacks.on_state_changed(callback)
    }

    fn unsubscribe(&self, id: SubscriptionId) -> bool {
        self.callbacks.unsubscribe(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_state_default() {
        let state = DeviceState::new();
        assert!(state.power(1).is_none());
    }

    #[cfg(feature = "http")]
    mod http_tests {
        use super::*;
        use crate::protocol::HttpConfig;

        #[test]
        fn http_device_builder_from_config() {
            let config = HttpConfig::new("192.168.1.100").with_credentials("admin", "pass");
            let builder = Device::<HttpClient>::http_config(config)
                .with_capabilities(Capabilities::neo_coolcam());
            assert!(builder.capabilities().is_some());
        }

        #[test]
        fn http_device_builder_from_host() {
            let builder = Device::<HttpClient>::http("192.168.1.100")
                .with_credentials("admin", "pass")
                .with_capabilities(Capabilities::neo_coolcam());
            assert!(builder.capabilities().is_some());
        }

        #[test]
        fn device_is_clone() {
            fn assert_clone<T: Clone>() {}
            assert_clone::<Device<HttpClient>>();
        }

        #[test]
        fn device_is_debug() {
            fn assert_debug<T: std::fmt::Debug>() {}
            assert_debug::<Device<HttpClient>>();
        }

        #[test]
        fn device_clone_shares_callbacks() {
            let client = HttpClient::new("192.168.1.100").unwrap();
            let device = Device::new(client, Capabilities::basic());
            let device_clone = device.clone();
            assert!(Arc::ptr_eq(&device.callbacks, &device_clone.callbacks));
        }

        #[test]
        fn device_clone_shares_protocol() {
            let client = HttpClient::new("192.168.1.100").unwrap();
            let device = Device::new(client, Capabilities::basic());
            let device_clone = device.clone();
            assert!(Arc::ptr_eq(&device.protocol, &device_clone.protocol));
        }
    }

    #[cfg(feature = "mqtt")]
    #[test]
    fn device_shared_mqtt_client_is_clone_and_debug() {
        use crate::protocol::SharedMqttClient;
        fn assert_clone<T: Clone>() {}
        fn assert_debug<T: std::fmt::Debug>() {}
        assert_clone::<Device<SharedMqttClient>>();
        assert_debug::<Device<SharedMqttClient>>();
    }
}
