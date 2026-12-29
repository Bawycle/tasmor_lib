// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device state tracking.
//!
//! This module provides [`DeviceState`], a comprehensive representation of a
//! Tasmota device's current state. It tracks:
//!
//! - **Power state** for up to 8 relays (POWER1-POWER8)
//! - **Light settings**: dimmer level, HSB color, color temperature, light mode
//! - **Energy readings**: voltage, current, power consumption, energy totals
//! - **System info**: uptime, Wi-Fi signal strength, free memory (read-only)
//! - **Identity**: firmware version, device name (near-immutable, read-only)
//!
//! # Design Philosophy
//!
//! All fields are `Option` types because device state may not be known until
//! the device reports it via telemetry or command response. This allows
//! partial state updates without losing existing information.
//!
//! # Usage with Events
//!
//! `DeviceState` works together with [`StateChange`](super::StateChange) to
//! provide an event-driven state management system:
//!
//! ```
//! use tasmor_lib::state::{DeviceState, StateChange};
//! use tasmor_lib::types::{PowerState, Dimmer};
//!
//! let mut state = DeviceState::new();
//!
//! // Apply changes from telemetry
//! let changes = vec![
//!     StateChange::power(1, PowerState::On),
//!     StateChange::dimmer(Dimmer::new(80).unwrap()),
//! ];
//!
//! for change in &changes {
//!     state.apply(change);
//! }
//!
//! // Query current state
//! assert_eq!(state.power(1), Some(PowerState::On));
//! assert_eq!(state.dimmer().map(|d| d.value()), Some(80));
//! ```

use std::time::Duration;

use crate::types::{
    ColorTemperature, Dimmer, FadeDuration, HsbColor, LightMode, PowerState, Scheme,
    TasmotaDateTime, WakeupDuration,
};

use super::StateChange;

/// System information from device telemetry.
///
/// Contains read-only diagnostic data like uptime and network status.
/// These values change frequently and do **not** trigger callbacks when updated.
///
/// # Data Sources
///
/// - **MQTT telemetry**: uptime and `wifi_rssi` from `tele/<topic>/STATE`
/// - **Status query** (HTTP and MQTT): All fields from `Status 0` command
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use tasmor_lib::state::SystemInfo;
///
/// let info = SystemInfo::new()
///     .with_uptime(Duration::from_secs(172_800))
///     .with_wifi_rssi(-60)
///     .with_heap(25000);
///
/// assert_eq!(info.uptime(), Some(Duration::from_secs(172_800)));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SystemInfo {
    /// Device uptime as duration.
    #[serde(
        serialize_with = "serialize_duration_as_secs",
        deserialize_with = "deserialize_duration_from_secs"
    )]
    uptime: Option<Duration>,
    /// Wi-Fi signal strength in dBm (typically -100 to 0, where 0 is best).
    wifi_rssi: Option<i8>,
    /// Free heap memory in kilobytes.
    heap: Option<u32>,
}

// Serde requires &Option<T> for the serialize_with attribute, not Option<&T>
#[allow(clippy::ref_option)]
fn serialize_duration_as_secs<S>(
    duration: &Option<Duration>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match duration {
        Some(d) => serializer.serialize_some(&d.as_secs()),
        None => serializer.serialize_none(),
    }
}

fn deserialize_duration_from_secs<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt: Option<u64> = serde::Deserialize::deserialize(deserializer)?;
    Ok(opt.map(Duration::from_secs))
}

impl SystemInfo {
    /// Creates a new empty system info.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the uptime.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use tasmor_lib::state::SystemInfo;
    ///
    /// let info = SystemInfo::new().with_uptime(Duration::from_secs(86400));
    /// assert_eq!(info.uptime(), Some(Duration::from_secs(86400)));
    /// ```
    #[must_use]
    pub fn with_uptime(mut self, duration: Duration) -> Self {
        self.uptime = Some(duration);
        self
    }

    /// Sets the Wi-Fi RSSI in dBm.
    #[must_use]
    pub fn with_wifi_rssi(mut self, rssi: i8) -> Self {
        self.wifi_rssi = Some(rssi);
        self
    }

    /// Sets the free heap memory in kilobytes.
    #[must_use]
    pub fn with_heap(mut self, heap_kb: u32) -> Self {
        self.heap = Some(heap_kb);
        self
    }

    /// Returns the device uptime.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use tasmor_lib::state::SystemInfo;
    ///
    /// let info = SystemInfo::new().with_uptime(Duration::from_secs(172_800));
    ///
    /// let uptime = info.uptime().unwrap();
    /// println!("Uptime: {} days", uptime.as_secs() / 86400);
    /// ```
    #[must_use]
    pub fn uptime(&self) -> Option<Duration> {
        self.uptime
    }

    /// Returns the Wi-Fi signal strength in dBm.
    ///
    /// Typical values range from -100 (weak) to 0 (strongest).
    /// A signal of -50 dBm or better is considered excellent.
    #[must_use]
    pub fn wifi_rssi(&self) -> Option<i8> {
        self.wifi_rssi
    }

    /// Returns the free heap memory in kilobytes.
    #[must_use]
    pub fn heap(&self) -> Option<u32> {
        self.heap
    }

    /// Updates fields from another `SystemInfo`, preserving existing values
    /// when the new value is `None`.
    pub fn merge(&mut self, other: &SystemInfo) {
        if other.uptime.is_some() {
            self.uptime = other.uptime;
        }
        if other.wifi_rssi.is_some() {
            self.wifi_rssi = other.wifi_rssi;
        }
        if other.heap.is_some() {
            self.heap = other.heap;
        }
    }

    /// Returns `true` if all fields are `None`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.uptime.is_none() && self.wifi_rssi.is_none() && self.heap.is_none()
    }
}

/// Stable identity metadata for a Tasmota device.
///
/// Unlike [`SystemInfo`], these values are near-immutable: they only change
/// when the device is reflashed (`firmware_version`) or reconfigured
/// (`device_name`). They are read from the `Status 0` response each time the
/// device state is queried and do **not** trigger callbacks.
///
/// Both fields are plain `String`s rather than newtypes: a Tasmota firmware
/// version (e.g. `"15.4.0(release-tasmota)"`) and a device name are opaque
/// identifiers with no domain invariant the library can enforce.
///
/// # Examples
///
/// ```
/// use tasmor_lib::state::DeviceIdentity;
///
/// let identity = DeviceIdentity::new()
///     .with_firmware_version("15.4.0(release-tasmota)")
///     .with_device_name("salon_right_wall_side_light");
///
/// assert_eq!(identity.firmware_version(), Some("15.4.0(release-tasmota)"));
/// assert_eq!(identity.device_name(), Some("salon_right_wall_side_light"));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DeviceIdentity {
    /// Firmware version string (`StatusFWR.Version`).
    firmware_version: Option<String>,
    /// Human-readable device name (`Status.DeviceName`).
    device_name: Option<String>,
}

impl DeviceIdentity {
    /// Creates a new empty device identity.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the firmware version.
    #[must_use]
    pub fn with_firmware_version(mut self, version: impl Into<String>) -> Self {
        self.firmware_version = Some(version.into());
        self
    }

    /// Sets the device name.
    #[must_use]
    pub fn with_device_name(mut self, name: impl Into<String>) -> Self {
        self.device_name = Some(name.into());
        self
    }

    /// Returns the firmware version.
    #[must_use]
    pub fn firmware_version(&self) -> Option<&str> {
        self.firmware_version.as_deref()
    }

    /// Returns the device name.
    #[must_use]
    pub fn device_name(&self) -> Option<&str> {
        self.device_name.as_deref()
    }

    /// Updates fields from another `DeviceIdentity`, preserving existing values
    /// when the new value is `None`.
    pub fn merge(&mut self, other: &DeviceIdentity) {
        if other.firmware_version.is_some() {
            self.firmware_version.clone_from(&other.firmware_version);
        }
        if other.device_name.is_some() {
            self.device_name.clone_from(&other.device_name);
        }
    }

    /// Returns `true` if all fields are `None`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.firmware_version.is_none() && self.device_name.is_none()
    }
}

/// Tracked state of a Tasmota device.
///
/// This struct maintains the current state of a device, including power states,
/// dimmer level, color settings, and energy readings. All fields are optional
/// because state may not be known until the device reports it.
///
/// With several meters, the energy readings are those of the whole device:
/// see [`EnergyReading`](crate::telemetry::EnergyReading).
///
/// # Maximum Relays
///
/// Tasmota supports up to 8 relays (POWER1-POWER8). The state tracks each
/// relay independently.
///
/// # Examples
///
/// ```
/// use tasmor_lib::state::DeviceState;
/// use tasmor_lib::types::PowerState;
///
/// let mut state = DeviceState::new();
/// state.set_power(1, PowerState::On);
/// assert_eq!(state.power(1), Some(PowerState::On));
/// ```
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DeviceState {
    /// Power state for each relay (indexed 0-7 for POWER1-POWER8).
    power: [Option<PowerState>; 8],
    /// Dimmer level (0-100).
    dimmer: Option<Dimmer>,
    /// HSB color (hue, saturation, brightness).
    hsb_color: Option<HsbColor>,
    /// Color temperature in mireds (153-500).
    color_temperature: Option<ColorTemperature>,
    /// Whether the color or the white LEDs are in use.
    light_mode: Option<LightMode>,
    /// Light scheme/effect (0-4).
    scheme: Option<Scheme>,
    /// Wakeup duration in seconds (1-3000).
    wakeup_duration: Option<WakeupDuration>,
    /// Whether fade transitions are enabled.
    fade_enabled: Option<bool>,
    /// Fade transition duration (1-40 raw value, 0.5-20 seconds).
    fade_duration: Option<FadeDuration>,
    /// Current power consumption in Watts.
    power_consumption: Option<f32>,
    /// Current voltage in Volts.
    voltage: Option<f32>,
    /// Current in Amperes.
    current: Option<f32>,
    /// Apparent power in VA.
    apparent_power: Option<f32>,
    /// Reactive power in `VAr`.
    reactive_power: Option<f32>,
    /// Power factor (0-1).
    power_factor: Option<f32>,
    /// Energy consumed today in kWh.
    energy_today: Option<f32>,
    /// Energy consumed yesterday in kWh.
    energy_yesterday: Option<f32>,
    /// Energy total in kWh.
    energy_total: Option<f32>,
    /// Timestamp when total energy counting started.
    total_start_time: Option<TasmotaDateTime>,
    /// AC frequency in Hz. `None` for DC monitors or devices that do not report it.
    frequency: Option<f32>,
    /// System diagnostic information (uptime, Wi-Fi, memory).
    ///
    /// This is read-only data that does **not** trigger callbacks.
    system_info: Option<SystemInfo>,
    /// Stable identity metadata (firmware version, device name).
    ///
    /// Near-immutable data populated from `Status 0`; does **not** trigger callbacks.
    identity: Option<DeviceIdentity>,
}

impl DeviceState {
    /// Creates a new empty device state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    // ========== Power State ==========

    /// Gets the power state for a specific relay.
    ///
    /// # Arguments
    ///
    /// * `index` - The relay index (1-8)
    ///
    /// # Returns
    ///
    /// Returns `None` if the index is out of range (0 or >8) or if the
    /// power state is unknown.
    #[must_use]
    pub fn power(&self, index: u8) -> Option<PowerState> {
        if index == 0 || index > 8 {
            return None;
        }
        self.power[usize::from(index - 1)]
    }

    /// Sets the power state for a specific relay.
    ///
    /// # Arguments
    ///
    /// * `index` - The relay index (1-8)
    /// * `state` - The power state to set
    ///
    /// Does nothing if index is 0 or greater than 8.
    pub fn set_power(&mut self, index: u8, state: PowerState) {
        if index > 0 && index <= 8 {
            self.power[usize::from(index - 1)] = Some(state);
        }
    }

    /// Clears the power state for a specific relay.
    pub fn clear_power(&mut self, index: u8) {
        if index > 0 && index <= 8 {
            self.power[usize::from(index - 1)] = None;
        }
    }

    /// Returns all known power states as (index, state) pairs.
    #[must_use]
    pub fn all_power_states(&self) -> Vec<(u8, PowerState)> {
        self.power
            .iter()
            .enumerate()
            .filter_map(|(i, state)| {
                state.map(|s| {
                    // Safe: i is 0-7, so i+1 fits in u8
                    #[allow(clippy::cast_possible_truncation)]
                    let index = (i + 1) as u8;
                    (index, s)
                })
            })
            .collect()
    }

    /// Returns `true` if any relay is on.
    #[must_use]
    pub fn is_any_on(&self) -> bool {
        self.power.iter().any(|s| matches!(s, Some(PowerState::On)))
    }

    // ========== Dimmer ==========

    /// Gets the dimmer level.
    #[must_use]
    pub fn dimmer(&self) -> Option<Dimmer> {
        self.dimmer
    }

    /// Sets the dimmer level.
    pub fn set_dimmer(&mut self, value: Dimmer) {
        self.dimmer = Some(value);
    }

    /// Clears the dimmer level.
    pub fn clear_dimmer(&mut self) {
        self.dimmer = None;
    }

    // ========== HSB Color ==========

    /// Gets the HSB color.
    #[must_use]
    pub fn hsb_color(&self) -> Option<HsbColor> {
        self.hsb_color
    }

    /// Sets the HSB color.
    pub fn set_hsb_color(&mut self, color: HsbColor) {
        self.hsb_color = Some(color);
    }

    /// Clears the HSB color.
    pub fn clear_hsb_color(&mut self) {
        self.hsb_color = None;
    }

    // ========== Color Temperature ==========

    /// Gets the color temperature.
    #[must_use]
    pub fn color_temperature(&self) -> Option<ColorTemperature> {
        self.color_temperature
    }

    /// Sets the color temperature.
    pub fn set_color_temperature(&mut self, ct: ColorTemperature) {
        self.color_temperature = Some(ct);
    }

    /// Clears the color temperature.
    pub fn clear_color_temperature(&mut self) {
        self.color_temperature = None;
    }

    // ========== Light Mode ==========

    /// Gets whether the color or the white LEDs are in use.
    ///
    /// `None` if the device did not tell, in particular if it has no white LEDs,
    /// or if its brightness is 0.
    #[must_use]
    pub fn light_mode(&self) -> Option<LightMode> {
        self.light_mode
    }

    /// Sets the light mode.
    pub fn set_light_mode(&mut self, mode: LightMode) {
        self.light_mode = Some(mode);
    }

    /// Clears the light mode.
    pub fn clear_light_mode(&mut self) {
        self.light_mode = None;
    }

    // ========== Scheme ==========

    /// Gets the light scheme/effect.
    #[must_use]
    pub fn scheme(&self) -> Option<Scheme> {
        self.scheme
    }

    /// Sets the light scheme/effect.
    pub fn set_scheme(&mut self, scheme: Scheme) {
        self.scheme = Some(scheme);
    }

    /// Clears the scheme.
    pub fn clear_scheme(&mut self) {
        self.scheme = None;
    }

    // ========== Wakeup Duration ==========

    /// Gets the wakeup duration.
    #[must_use]
    pub fn wakeup_duration(&self) -> Option<WakeupDuration> {
        self.wakeup_duration
    }

    /// Sets the wakeup duration.
    pub fn set_wakeup_duration(&mut self, duration: WakeupDuration) {
        self.wakeup_duration = Some(duration);
    }

    /// Clears the wakeup duration.
    pub fn clear_wakeup_duration(&mut self) {
        self.wakeup_duration = None;
    }

    // ========== Fade Settings ==========

    /// Gets whether fade transitions are enabled.
    #[must_use]
    pub fn fade_enabled(&self) -> Option<bool> {
        self.fade_enabled
    }

    /// Sets whether fade transitions are enabled.
    pub fn set_fade_enabled(&mut self, enabled: bool) {
        self.fade_enabled = Some(enabled);
    }

    /// Clears the fade enabled state.
    pub fn clear_fade_enabled(&mut self) {
        self.fade_enabled = None;
    }

    /// Gets the fade transition duration.
    #[must_use]
    pub fn fade_duration(&self) -> Option<FadeDuration> {
        self.fade_duration
    }

    /// Sets the fade transition duration.
    pub fn set_fade_duration(&mut self, duration: FadeDuration) {
        self.fade_duration = Some(duration);
    }

    /// Clears the fade duration.
    pub fn clear_fade_duration(&mut self) {
        self.fade_duration = None;
    }

    // ========== Energy Monitoring ==========

    /// Gets the current power consumption in Watts.
    #[must_use]
    pub fn power_consumption(&self) -> Option<f32> {
        self.power_consumption
    }

    /// Sets the power consumption.
    pub fn set_power_consumption(&mut self, watts: f32) {
        self.power_consumption = Some(watts);
    }

    /// Gets the current voltage in Volts.
    #[must_use]
    pub fn voltage(&self) -> Option<f32> {
        self.voltage
    }

    /// Sets the voltage.
    pub fn set_voltage(&mut self, volts: f32) {
        self.voltage = Some(volts);
    }

    /// Gets the current in Amperes.
    #[must_use]
    pub fn current(&self) -> Option<f32> {
        self.current
    }

    /// Sets the current.
    pub fn set_current(&mut self, amps: f32) {
        self.current = Some(amps);
    }

    /// Gets the total energy consumption in kWh.
    #[must_use]
    pub fn energy_total(&self) -> Option<f32> {
        self.energy_total
    }

    /// Sets the total energy.
    pub fn set_energy_total(&mut self, kwh: f32) {
        self.energy_total = Some(kwh);
    }

    /// Gets the apparent power in VA.
    #[must_use]
    pub fn apparent_power(&self) -> Option<f32> {
        self.apparent_power
    }

    /// Sets the apparent power.
    pub fn set_apparent_power(&mut self, va: f32) {
        self.apparent_power = Some(va);
    }

    /// Gets the reactive power in `VAr`.
    #[must_use]
    pub fn reactive_power(&self) -> Option<f32> {
        self.reactive_power
    }

    /// Sets the reactive power.
    pub fn set_reactive_power(&mut self, var: f32) {
        self.reactive_power = Some(var);
    }

    /// Gets the power factor (0-1).
    #[must_use]
    pub fn power_factor(&self) -> Option<f32> {
        self.power_factor
    }

    /// Sets the power factor.
    pub fn set_power_factor(&mut self, factor: f32) {
        self.power_factor = Some(factor);
    }

    /// Gets the energy consumed today in kWh.
    #[must_use]
    pub fn energy_today(&self) -> Option<f32> {
        self.energy_today
    }

    /// Sets the energy consumed today.
    pub fn set_energy_today(&mut self, kwh: f32) {
        self.energy_today = Some(kwh);
    }

    /// Gets the energy consumed yesterday in kWh.
    #[must_use]
    pub fn energy_yesterday(&self) -> Option<f32> {
        self.energy_yesterday
    }

    /// Sets the energy consumed yesterday.
    pub fn set_energy_yesterday(&mut self, kwh: f32) {
        self.energy_yesterday = Some(kwh);
    }

    /// Gets the timestamp when total energy counting started.
    ///
    /// Returns a [`TasmotaDateTime`] which provides both:
    /// - `naive()` - the datetime without timezone (always available)
    /// - `to_datetime()` - the timezone-aware datetime (if timezone was known)
    #[must_use]
    pub fn total_start_time(&self) -> Option<&TasmotaDateTime> {
        self.total_start_time.as_ref()
    }

    /// Sets the timestamp when total energy counting started.
    pub fn set_total_start_time(&mut self, time: TasmotaDateTime) {
        self.total_start_time = Some(time);
    }

    /// Gets the AC frequency in Hz, or `None` for DC monitors or devices that do not report it.
    #[must_use]
    pub fn frequency(&self) -> Option<f32> {
        self.frequency
    }

    /// Sets the AC frequency.
    pub fn set_frequency(&mut self, hz: f32) {
        self.frequency = Some(hz);
    }

    // ========== System Info ==========

    /// Gets the system diagnostic information.
    ///
    /// System info includes uptime, Wi-Fi signal strength, and free memory.
    /// This data does **not** trigger callbacks when updated.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use tasmor_lib::state::{DeviceState, SystemInfo};
    ///
    /// let mut state = DeviceState::new();
    /// state.set_system_info(SystemInfo::new().with_uptime(Duration::from_secs(172_800)));
    ///
    /// if let Some(info) = state.system_info() {
    ///     let uptime = info.uptime().unwrap_or(Duration::ZERO);
    ///     println!("Uptime: {} seconds", uptime.as_secs());
    /// }
    /// ```
    #[must_use]
    pub fn system_info(&self) -> Option<&SystemInfo> {
        self.system_info.as_ref()
    }

    /// Sets the system diagnostic information.
    pub fn set_system_info(&mut self, info: SystemInfo) {
        self.system_info = Some(info);
    }

    /// Updates system information, merging with existing data.
    ///
    /// This preserves existing values when the new `SystemInfo` has `None` fields.
    pub fn update_system_info(&mut self, info: &SystemInfo) {
        if let Some(existing) = &mut self.system_info {
            existing.merge(info);
        } else {
            self.system_info = Some(info.clone());
        }
    }

    /// Gets the device identity metadata (firmware version, device name).
    ///
    /// This near-immutable data does **not** trigger callbacks when updated.
    ///
    /// # Examples
    ///
    /// ```
    /// use tasmor_lib::state::{DeviceState, DeviceIdentity};
    ///
    /// let mut state = DeviceState::new();
    /// state.set_identity(DeviceIdentity::new().with_firmware_version("15.4.0"));
    ///
    /// if let Some(identity) = state.identity() {
    ///     println!("Firmware: {:?}", identity.firmware_version());
    /// }
    /// ```
    #[must_use]
    pub fn identity(&self) -> Option<&DeviceIdentity> {
        self.identity.as_ref()
    }

    /// Sets the device identity metadata.
    pub fn set_identity(&mut self, identity: DeviceIdentity) {
        self.identity = Some(identity);
    }

    /// Updates device identity, merging with existing data.
    ///
    /// This preserves existing values when the new `DeviceIdentity` has `None` fields.
    pub fn update_identity(&mut self, identity: &DeviceIdentity) {
        if let Some(existing) = &mut self.identity {
            existing.merge(identity);
        } else {
            self.identity = Some(identity.clone());
        }
    }

    /// Returns the device uptime.
    ///
    /// This is a convenience method equivalent to
    /// `state.system_info().and_then(|i| i.uptime())`.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use tasmor_lib::state::{DeviceState, SystemInfo};
    ///
    /// let mut state = DeviceState::new();
    /// state.set_system_info(SystemInfo::new().with_uptime(Duration::from_secs(172_800)));
    ///
    /// let uptime = state.uptime().unwrap();
    /// println!("Uptime: {} days", uptime.as_secs() / 86400);
    /// ```
    #[must_use]
    pub fn uptime(&self) -> Option<Duration> {
        self.system_info.as_ref().and_then(SystemInfo::uptime)
    }

    // ========== State Changes ==========

    /// Applies a state change and returns whether the state actually changed.
    ///
    /// # Returns
    ///
    /// Returns `true` if the state was modified, `false` if it was already
    /// at the target value.
    #[allow(clippy::too_many_lines)]
    // Match arms for each StateChange variant are straightforward and splitting
    // would reduce readability without improving maintainability
    pub fn apply(&mut self, change: &StateChange) -> bool {
        match change {
            StateChange::Power { index, state } => {
                let current = self.power(*index);
                if current == Some(*state) {
                    false
                } else {
                    self.set_power(*index, *state);
                    true
                }
            }
            StateChange::Dimmer(value) => {
                if self.dimmer == Some(*value) {
                    false
                } else {
                    self.dimmer = Some(*value);
                    true
                }
            }
            StateChange::HsbColor(color) => {
                if self.hsb_color == Some(*color) {
                    false
                } else {
                    self.hsb_color = Some(*color);
                    true
                }
            }
            StateChange::ColorTemperature(ct) => {
                if self.color_temperature == Some(*ct) {
                    false
                } else {
                    self.color_temperature = Some(*ct);
                    true
                }
            }
            StateChange::LightMode(mode) => self.light_mode.replace(*mode) != Some(*mode),
            StateChange::Scheme(scheme) => {
                if self.scheme == Some(*scheme) {
                    false
                } else {
                    self.scheme = Some(*scheme);
                    true
                }
            }
            StateChange::WakeupDuration(duration) => {
                if self.wakeup_duration == Some(*duration) {
                    false
                } else {
                    self.wakeup_duration = Some(*duration);
                    true
                }
            }
            StateChange::FadeEnabled(enabled) => {
                if self.fade_enabled == Some(*enabled) {
                    false
                } else {
                    self.fade_enabled = Some(*enabled);
                    true
                }
            }
            StateChange::FadeDuration(duration) => {
                if self.fade_duration == Some(*duration) {
                    false
                } else {
                    self.fade_duration = Some(*duration);
                    true
                }
            }
            StateChange::Energy {
                power,
                voltage,
                current,
                apparent_power,
                reactive_power,
                power_factor,
                energy_today,
                energy_yesterday,
                energy_total,
                total_start_time,
                frequency,
            } => {
                let mut changed = false;

                // Helper macro to update optional numeric fields
                macro_rules! update_if_some {
                    ($field:ident, $value:expr) => {
                        if let Some(v) = $value {
                            if self.$field != Some(*v) {
                                self.$field = Some(*v);
                                changed = true;
                            }
                        }
                    };
                }

                update_if_some!(power_consumption, power);
                update_if_some!(voltage, voltage);
                update_if_some!(current, current);
                update_if_some!(apparent_power, apparent_power);
                update_if_some!(reactive_power, reactive_power);
                update_if_some!(power_factor, power_factor);
                update_if_some!(energy_today, energy_today);
                update_if_some!(energy_yesterday, energy_yesterday);
                update_if_some!(energy_total, energy_total);
                update_if_some!(frequency, frequency);

                // Handle datetime field separately (not a Copy type)
                if let Some(time) = total_start_time
                    && self.total_start_time.as_ref() != Some(time)
                {
                    self.total_start_time = Some(time.clone());
                    changed = true;
                }

                changed
            }
            StateChange::Batch(changes) => {
                let mut any_changed = false;
                for c in changes {
                    if self.apply(c) {
                        any_changed = true;
                    }
                }
                any_changed
            }
        }
    }

    /// Clears all state, resetting to unknown.
    pub fn clear(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_state_is_empty() {
        let state = DeviceState::new();
        assert!(state.power(1).is_none());
        assert!(state.dimmer().is_none());
        assert!(state.hsb_color().is_none());
        assert!(state.color_temperature().is_none());
        assert!(state.power_consumption().is_none());
    }

    #[test]
    fn power_state_management() {
        let mut state = DeviceState::new();

        state.set_power(1, PowerState::On);
        assert_eq!(state.power(1), Some(PowerState::On));
        assert!(state.power(2).is_none());

        state.set_power(2, PowerState::Off);
        assert_eq!(state.power(2), Some(PowerState::Off));

        state.clear_power(1);
        assert!(state.power(1).is_none());
    }

    #[test]
    fn power_index_bounds() {
        let mut state = DeviceState::new();

        // Index 0 is invalid
        state.set_power(0, PowerState::On);
        assert!(state.power(0).is_none());

        // Index 9 is out of range
        state.set_power(9, PowerState::On);
        assert!(state.power(9).is_none());

        // Index 8 is valid
        state.set_power(8, PowerState::On);
        assert_eq!(state.power(8), Some(PowerState::On));
    }

    #[test]
    fn all_power_states() {
        let mut state = DeviceState::new();
        state.set_power(1, PowerState::On);
        state.set_power(3, PowerState::Off);
        state.set_power(5, PowerState::On);

        let states = state.all_power_states();
        assert_eq!(states.len(), 3);
        assert!(states.contains(&(1, PowerState::On)));
        assert!(states.contains(&(3, PowerState::Off)));
        assert!(states.contains(&(5, PowerState::On)));
    }

    #[test]
    fn is_any_on() {
        let mut state = DeviceState::new();
        assert!(!state.is_any_on());

        state.set_power(1, PowerState::Off);
        assert!(!state.is_any_on());

        state.set_power(2, PowerState::On);
        assert!(state.is_any_on());
    }

    #[test]
    fn apply_power_change() {
        let mut state = DeviceState::new();

        let change = StateChange::Power {
            index: 1,
            state: PowerState::On,
        };
        assert!(state.apply(&change));
        assert_eq!(state.power(1), Some(PowerState::On));

        // Applying same state returns false
        assert!(!state.apply(&change));
    }

    #[test]
    fn apply_dimmer_change() {
        let mut state = DeviceState::new();
        let dimmer = Dimmer::new(75).unwrap();

        let change = StateChange::Dimmer(dimmer);
        assert!(state.apply(&change));
        assert_eq!(state.dimmer(), Some(dimmer));
    }

    #[test]
    fn apply_batch_changes() {
        let mut state = DeviceState::new();

        let changes = StateChange::Batch(vec![
            StateChange::Power {
                index: 1,
                state: PowerState::On,
            },
            StateChange::Dimmer(Dimmer::new(50).unwrap()),
        ]);

        assert!(state.apply(&changes));
        assert_eq!(state.power(1), Some(PowerState::On));
        assert_eq!(state.dimmer(), Some(Dimmer::new(50).unwrap()));
    }

    #[test]
    fn clear_resets_state() {
        let mut state = DeviceState::new();
        state.set_power(1, PowerState::On);
        state.set_dimmer(Dimmer::new(75).unwrap());

        state.clear();

        assert!(state.power(1).is_none());
        assert!(state.dimmer().is_none());
    }

    #[test]
    fn apply_batch_with_hsb_color() {
        use crate::types::HsbColor;

        let mut state = DeviceState::new();
        let hsb = HsbColor::new(360, 100, 100).unwrap();

        let changes = StateChange::Batch(vec![
            StateChange::Power {
                index: 1,
                state: PowerState::Off,
            },
            StateChange::Dimmer(Dimmer::new(100).unwrap()),
            StateChange::HsbColor(hsb),
        ]);

        assert!(state.apply(&changes));
        assert_eq!(state.power(1), Some(PowerState::Off));
        assert_eq!(state.dimmer(), Some(Dimmer::new(100).unwrap()));

        // Verify HsbColor was applied
        let applied_hsb = state.hsb_color().expect("HsbColor should be set");
        assert_eq!(applied_hsb.hue(), 360);
        assert_eq!(applied_hsb.saturation(), 100);
        assert_eq!(applied_hsb.brightness(), 100);
    }

    #[test]
    fn apply_state_from_tasmota_telemetry() {
        use crate::telemetry::TelemetryState;

        // Real Tasmota RESULT JSON from logs
        let json = r#"{
            "Time":"2025-12-24T14:24:03",
            "Uptime":"1T23:46:58",
            "UptimeSec":172018,
            "Heap":25,
            "SleepMode":"Dynamic",
            "Sleep":50,
            "LoadAvg":19,
            "MqttCount":1,
            "POWER":"OFF",
            "Dimmer":100,
            "Color":"FF00000000",
            "HSBColor":"360,100,100",
            "White":0,
            "CT":153,
            "Channel":[100,0,0,0,0],
            "Scheme":0,
            "Fade":"ON",
            "Speed":2,
            "LedTable":"ON",
            "Wifi":{"AP":1}
        }"#;

        // Parse telemetry
        let telemetry: TelemetryState = serde_json::from_str(json).unwrap();
        let changes = telemetry.to_state_changes();

        // Apply to DeviceState
        let mut state = DeviceState::new();
        for change in changes {
            state.apply(&change);
        }

        // Verify all fields are correctly set
        assert_eq!(state.power(1), Some(PowerState::Off));
        assert_eq!(state.dimmer(), Some(Dimmer::new(100).unwrap()));

        // This is the key assertion - HSBColor must be set
        let hsb = state
            .hsb_color()
            .expect("HSBColor should be set from telemetry");
        assert_eq!(hsb.hue(), 360);
        assert_eq!(hsb.saturation(), 100);
        assert_eq!(hsb.brightness(), 100);

        // Color temperature should also be set
        assert!(state.color_temperature().is_some());
        assert_eq!(state.color_temperature().unwrap().value(), 153);

        // Both are reported, but the light is set to the color
        assert_eq!(state.light_mode(), Some(LightMode::Color));

        // Fade should be enabled
        assert_eq!(state.fade_enabled(), Some(true));

        // Fade duration should be set
        assert_eq!(state.fade_duration().map(|s| s.value()), Some(2));
    }

    #[test]
    fn fade_getters_setters() {
        let mut state = DeviceState::new();

        // Initially None
        assert!(state.fade_enabled().is_none());
        assert!(state.fade_duration().is_none());

        // Set fade enabled
        state.set_fade_enabled(true);
        assert_eq!(state.fade_enabled(), Some(true));

        state.set_fade_enabled(false);
        assert_eq!(state.fade_enabled(), Some(false));

        // Set fade duration
        let duration = FadeDuration::from_raw(15).unwrap();
        state.set_fade_duration(duration);
        assert_eq!(state.fade_duration(), Some(duration));

        // Clear
        state.clear_fade_enabled();
        state.clear_fade_duration();
        assert!(state.fade_enabled().is_none());
        assert!(state.fade_duration().is_none());
    }

    #[test]
    fn apply_fade_changes() {
        let mut state = DeviceState::new();

        // Apply fade enabled
        let change = StateChange::FadeEnabled(true);
        assert!(state.apply(&change));
        assert_eq!(state.fade_enabled(), Some(true));

        // Applying same state returns false
        assert!(!state.apply(&change));

        // Apply fade duration
        let duration = FadeDuration::from_raw(20).unwrap();
        let change = StateChange::FadeDuration(duration);
        assert!(state.apply(&change));
        assert_eq!(state.fade_duration(), Some(duration));
    }

    // ========== SystemInfo Tests ==========

    #[test]
    fn system_info_new_is_empty() {
        let info = SystemInfo::new();
        assert!(info.is_empty());
        assert!(info.uptime().is_none());
        assert!(info.wifi_rssi().is_none());
        assert!(info.heap().is_none());
    }

    #[test]
    fn system_info_builder_pattern() {
        let info = SystemInfo::new()
            .with_uptime(Duration::from_secs(172_800))
            .with_wifi_rssi(-55)
            .with_heap(25000);

        assert!(!info.is_empty());
        assert_eq!(info.uptime(), Some(Duration::from_secs(172_800)));
        assert_eq!(info.wifi_rssi(), Some(-55));
        assert_eq!(info.heap(), Some(25000));
    }

    #[test]
    fn system_info_merge_preserves_existing() {
        let mut info = SystemInfo::new()
            .with_uptime(Duration::from_secs(100))
            .with_wifi_rssi(-50);

        // Merge with partial update (only heap)
        let update = SystemInfo::new().with_heap(30000);
        info.merge(&update);

        // Original values preserved, new value added
        assert_eq!(info.uptime(), Some(Duration::from_secs(100)));
        assert_eq!(info.wifi_rssi(), Some(-50));
        assert_eq!(info.heap(), Some(30000));
    }

    #[test]
    fn system_info_merge_updates_values() {
        let mut info = SystemInfo::new()
            .with_uptime(Duration::from_secs(100))
            .with_wifi_rssi(-50);

        // Merge with overlapping update
        let update = SystemInfo::new()
            .with_uptime(Duration::from_secs(200))
            .with_heap(30000);
        info.merge(&update);

        // Updated values
        assert_eq!(info.uptime(), Some(Duration::from_secs(200)));
        assert_eq!(info.wifi_rssi(), Some(-50)); // Preserved
        assert_eq!(info.heap(), Some(30000));
    }

    #[test]
    fn device_state_system_info_getters_setters() {
        let mut state = DeviceState::new();

        // Initially None
        assert!(state.system_info().is_none());
        assert!(state.uptime().is_none());

        // Set system info
        let info = SystemInfo::new().with_uptime(Duration::from_secs(172_800));
        state.set_system_info(info);

        assert!(state.system_info().is_some());
        assert_eq!(state.uptime(), Some(Duration::from_secs(172_800)));
    }

    #[test]
    fn device_state_update_system_info() {
        let mut state = DeviceState::new();

        // Update on empty state
        let info1 = SystemInfo::new().with_uptime(Duration::from_secs(100));
        state.update_system_info(&info1);
        assert_eq!(state.uptime(), Some(Duration::from_secs(100)));

        // Update with merge
        let info2 = SystemInfo::new().with_wifi_rssi(-55);
        state.update_system_info(&info2);

        let sys_info = state.system_info().unwrap();
        assert_eq!(sys_info.uptime(), Some(Duration::from_secs(100))); // Preserved
        assert_eq!(sys_info.wifi_rssi(), Some(-55)); // Added
    }

    #[test]
    fn device_state_clear_clears_system_info() {
        let mut state = DeviceState::new();
        state.set_system_info(SystemInfo::new().with_uptime(Duration::from_secs(172_800)));

        state.clear();

        assert!(state.system_info().is_none());
    }

    #[test]
    fn system_info_serialization() {
        let info = SystemInfo::new()
            .with_uptime(Duration::from_secs(172_800))
            .with_wifi_rssi(-55)
            .with_heap(25000);

        let json = serde_json::to_string(&info).unwrap();
        let deserialized: SystemInfo = serde_json::from_str(&json).unwrap();

        assert_eq!(info, deserialized);
    }

    #[test]
    fn device_state_with_system_info_serialization() {
        let mut state = DeviceState::new();
        state.set_power(1, PowerState::On);
        state.set_system_info(
            SystemInfo::new()
                .with_uptime(Duration::from_secs(172_800))
                .with_wifi_rssi(-55),
        );

        let json = serde_json::to_string(&state).unwrap();
        let deserialized: DeviceState = serde_json::from_str(&json).unwrap();

        assert_eq!(state, deserialized);
        assert_eq!(deserialized.uptime(), Some(Duration::from_secs(172_800)));
    }

    // ========== DeviceIdentity Tests ==========

    #[test]
    fn device_identity_new_is_empty() {
        let identity = DeviceIdentity::new();
        assert!(identity.is_empty());
        assert!(identity.firmware_version().is_none());
        assert!(identity.device_name().is_none());
    }

    #[test]
    fn device_identity_builder_pattern() {
        let identity = DeviceIdentity::new()
            .with_firmware_version("15.4.0(release-tasmota)")
            .with_device_name("salon_right_wall_side_light");

        assert!(!identity.is_empty());
        assert_eq!(identity.firmware_version(), Some("15.4.0(release-tasmota)"));
        assert_eq!(identity.device_name(), Some("salon_right_wall_side_light"));
    }

    #[test]
    fn device_identity_empty_string_accepted() {
        // The struct itself does not normalize empty strings: `Some("")` is a
        // distinct, observable value. Normalization to `None` happens at the
        // call site in `query_state()`.
        let identity = DeviceIdentity::new().with_firmware_version("");
        assert_eq!(identity.firmware_version(), Some(""));
        assert!(!identity.is_empty());
    }

    #[test]
    fn device_identity_merge_preserves_existing() {
        let mut identity = DeviceIdentity::new().with_firmware_version("15.4.0");

        // Merge with partial update (only device name)
        let update = DeviceIdentity::new().with_device_name("kitchen_plug");
        identity.merge(&update);

        // Original value preserved, new value added
        assert_eq!(identity.firmware_version(), Some("15.4.0"));
        assert_eq!(identity.device_name(), Some("kitchen_plug"));
    }

    #[test]
    fn device_identity_merge_updates_values() {
        let mut identity = DeviceIdentity::new()
            .with_firmware_version("15.2.0")
            .with_device_name("old_name");

        // Merge with overlapping update
        let update = DeviceIdentity::new().with_firmware_version("15.4.0");
        identity.merge(&update);

        assert_eq!(identity.firmware_version(), Some("15.4.0")); // Updated
        assert_eq!(identity.device_name(), Some("old_name")); // Preserved
    }

    #[test]
    fn device_identity_merge_both_none_stays_empty() {
        let mut identity = DeviceIdentity::new();
        identity.merge(&DeviceIdentity::new());
        assert!(identity.is_empty());
    }

    #[test]
    fn device_identity_serialization() {
        let identity = DeviceIdentity::new()
            .with_firmware_version("15.4.0(release-tasmota)")
            .with_device_name("salon_right_wall_side_light");

        let json = serde_json::to_string(&identity).unwrap();
        let deserialized: DeviceIdentity = serde_json::from_str(&json).unwrap();

        assert_eq!(identity, deserialized);
    }

    #[test]
    fn device_state_identity_none_by_default() {
        let state = DeviceState::new();
        assert!(state.identity().is_none());
    }

    #[test]
    fn device_state_identity_getters_setters() {
        let mut state = DeviceState::new();

        // Initially None
        assert!(state.identity().is_none());

        // Set identity
        let identity = DeviceIdentity::new().with_firmware_version("15.4.0");
        state.set_identity(identity);

        assert!(state.identity().is_some());
        assert_eq!(state.identity().unwrap().firmware_version(), Some("15.4.0"));
    }

    #[test]
    fn device_state_update_identity_from_none() {
        let mut state = DeviceState::new();

        // Update on empty state must create Some(...)
        let identity = DeviceIdentity::new().with_firmware_version("15.4.0");
        state.update_identity(&identity);

        assert!(state.identity().is_some());
        assert_eq!(state.identity().unwrap().firmware_version(), Some("15.4.0"));
    }

    #[test]
    fn device_state_update_identity_merge() {
        let mut state = DeviceState::new();

        let identity1 = DeviceIdentity::new().with_firmware_version("15.4.0");
        state.update_identity(&identity1);

        let identity2 = DeviceIdentity::new().with_device_name("kitchen_plug");
        state.update_identity(&identity2);

        let identity = state.identity().unwrap();
        assert_eq!(identity.firmware_version(), Some("15.4.0")); // Preserved
        assert_eq!(identity.device_name(), Some("kitchen_plug")); // Added
    }

    #[test]
    fn device_state_clear_also_clears_identity() {
        let mut state = DeviceState::new();
        state.set_identity(DeviceIdentity::new().with_firmware_version("15.4.0"));

        state.clear();

        assert!(state.identity().is_none());
    }

    #[test]
    fn device_state_with_identity_serialization() {
        let mut state = DeviceState::new();
        state.set_power(1, PowerState::On);
        state.set_identity(
            DeviceIdentity::new()
                .with_firmware_version("15.4.0(release-tasmota)")
                .with_device_name("salon_right_wall_side_light"),
        );

        let json = serde_json::to_string(&state).unwrap();
        let deserialized: DeviceState = serde_json::from_str(&json).unwrap();

        assert_eq!(state, deserialized);
        assert_eq!(
            deserialized.identity().unwrap().firmware_version(),
            Some("15.4.0(release-tasmota)")
        );
    }

    #[test]
    fn device_state_v0_10_json_deserializes_without_newer_fields() {
        // A DeviceState serialized by an older version has no `identity` and no
        // `light_mode` key. serde treats a missing Option field as None.
        let json = r#"{
            "power": [null, null, null, null, null, null, null, null],
            "dimmer": null,
            "hsb_color": null,
            "color_temperature": null,
            "scheme": null,
            "wakeup_duration": null,
            "fade_enabled": null,
            "fade_duration": null,
            "power_consumption": null,
            "voltage": null,
            "current": null,
            "apparent_power": null,
            "reactive_power": null,
            "power_factor": null,
            "energy_today": null,
            "energy_yesterday": null,
            "energy_total": null,
            "total_start_time": null,
            "frequency": null,
            "system_info": null
        }"#;

        let state: DeviceState = serde_json::from_str(json).unwrap();
        assert!(state.identity().is_none());
        assert!(state.light_mode().is_none());
    }
}
