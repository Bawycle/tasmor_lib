// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Energy monitoring response parsing.

use crate::energy_measurements::EnergyMeasurements;
use crate::state::StateChange;
use crate::types::TasmotaDateTime;
use serde::Deserialize;

/// Energy monitoring response from Status 10 command.
///
/// Note: Status 10 replaces the deprecated Status 8 for sensor data.
/// Reference: <https://tasmota.github.io/docs/Commands/#management>
///
/// Contains power consumption data including:
/// - Current power (Watts)
/// - Voltage (Volts)
/// - Current (Amperes)
/// - Total energy consumed (kWh)
/// - Today's energy consumption (kWh)
/// - Yesterday's energy consumption (kWh)
///
/// # Examples
///
/// ```
/// use tasmor_lib::response::EnergyResponse;
///
/// let json = r#"{
///     "StatusSNS": {
///         "Time": "2024-01-01T12:00:00",
///         "ENERGY": {
///             "TotalStartTime": "2023-01-01T00:00:00",
///             "Total": 123.456,
///             "Yesterday": 1.234,
///             "Today": 0.567,
///             "Power": 45,
///             "Voltage": 230,
///             "Current": 0.196
///         }
///     }
/// }"#;
/// let response: EnergyResponse = serde_json::from_str(json).unwrap();
/// let energy = response.energy().unwrap();
/// assert_eq!(energy.power, Some(45.0));
/// assert_eq!(energy.voltage, Some(230.0));
/// ```
#[derive(Debug, Clone, Deserialize)]
pub struct EnergyResponse {
    /// Sensor status containing energy data.
    #[serde(rename = "StatusSNS")]
    pub status_sns: Option<SensorStatus>,

    /// Direct energy data (when using Energy command directly).
    #[serde(rename = "ENERGY")]
    pub direct_energy: Option<EnergyData>,
}

impl EnergyResponse {
    /// Returns the energy data from the response.
    #[must_use]
    pub fn energy(&self) -> Option<&EnergyData> {
        self.status_sns
            .as_ref()
            .and_then(|s| s.energy.as_ref())
            .or(self.direct_energy.as_ref())
    }

    /// Returns the current power consumption in Watts.
    #[must_use]
    pub fn power(&self) -> Option<f32> {
        self.energy().and_then(|e| e.power)
    }

    /// Returns the current voltage in Volts.
    #[must_use]
    pub fn voltage(&self) -> Option<f32> {
        self.energy().and_then(|e| e.voltage)
    }

    /// Returns the current in Amperes.
    #[must_use]
    pub fn current(&self) -> Option<f32> {
        self.energy().and_then(|e| e.current)
    }

    /// Returns the total energy consumed in kWh.
    #[must_use]
    pub fn total_energy(&self) -> Option<f32> {
        self.energy().and_then(|e| e.total)
    }

    /// Returns today's energy consumption in kWh.
    #[must_use]
    pub fn today_energy(&self) -> Option<f32> {
        self.energy().and_then(|e| e.today)
    }

    /// Returns yesterday's energy consumption in kWh.
    #[must_use]
    pub fn yesterday_energy(&self) -> Option<f32> {
        self.energy().and_then(|e| e.yesterday)
    }

    /// Returns the AC frequency in Hz, or `None` for DC monitors or devices that do not report it.
    #[must_use]
    pub fn frequency(&self) -> Option<f32> {
        self.energy().and_then(|e| e.frequency)
    }
}

/// Sensor status wrapper containing energy and other sensor data.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SensorStatus {
    /// Timestamp of the reading.
    #[serde(default)]
    pub time: String,

    /// Energy monitoring data.
    #[serde(rename = "ENERGY")]
    pub energy: Option<EnergyData>,
}

/// Energy monitoring data.
///
/// A value that is not reported or cannot be read is `None`, which is not the
/// same as 0.
///
/// With several meters, the values are those of the whole device: powers,
/// currents and energies are added up, the voltage and the frequency are those
/// of the first meter, and the power factor is computed from the total powers.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "EnergyMeasurements")]
pub struct EnergyData {
    /// Start time for total energy counting.
    pub total_start_time: Option<TasmotaDateTime>,

    /// Total energy consumed in kWh.
    pub total: Option<f32>,

    /// Yesterday's energy consumption in kWh.
    pub yesterday: Option<f32>,

    /// Today's energy consumption in kWh.
    pub today: Option<f32>,

    /// Current power consumption in Watts.
    pub power: Option<f32>,

    /// Apparent power in `VA`.
    pub apparent_power: Option<f32>,

    /// Reactive power in `VAr`.
    pub reactive_power: Option<f32>,

    /// Power factor (0-1).
    pub factor: Option<f32>,

    /// Voltage in Volts.
    pub voltage: Option<f32>,

    /// Current in Amperes.
    pub current: Option<f32>,

    /// AC frequency in Hz. Not reported by DC monitors.
    pub frequency: Option<f32>,
}

impl From<EnergyMeasurements> for EnergyData {
    fn from(energy: EnergyMeasurements) -> Self {
        Self {
            total_start_time: energy
                .total_start_time
                .as_deref()
                .and_then(TasmotaDateTime::parse),
            total: energy.total,
            yesterday: energy.yesterday,
            today: energy.today,
            power: energy.power,
            apparent_power: energy.apparent_power,
            reactive_power: energy.reactive_power,
            factor: energy.factor,
            voltage: energy.voltage,
            current: energy.current,
            frequency: energy.frequency,
        }
    }
}

impl EnergyData {
    /// Returns the power factor as a percentage (0-100).
    #[must_use]
    pub fn power_factor_percent(&self) -> Option<f32> {
        self.factor.map(|factor| factor * 100.0)
    }

    /// Returns whether the device is currently consuming power.
    #[must_use]
    pub fn is_consuming(&self) -> Option<bool> {
        self.power.map(|power| power > 0.0)
    }

    /// Calculates the estimated daily cost based on current power and price per kWh.
    #[must_use]
    pub fn estimated_daily_cost(&self, price_per_kwh: f32) -> Option<f32> {
        self.power
            .map(|power| power * 24.0 / 1000.0 * price_per_kwh)
    }
}

impl From<&EnergyData> for StateChange {
    fn from(energy: &EnergyData) -> Self {
        Self::Energy {
            power: energy.power,
            voltage: energy.voltage,
            current: energy.current,
            apparent_power: energy.apparent_power,
            reactive_power: energy.reactive_power,
            power_factor: energy.factor,
            energy_today: energy.today,
            energy_yesterday: energy.yesterday,
            energy_total: energy.total,
            total_start_time: energy.total_start_time.clone(),
            frequency: energy.frequency,
        }
    }
}

#[cfg(test)]
mod tests {
    use approx::assert_abs_diff_eq;

    use super::*;

    #[test]
    fn parse_energy_response_0() {
        let json = r#"{
            "StatusSNS": {
                "Time": "2024-01-01T12:00:00",
                "ENERGY": {
                    "TotalStartTime": "2023-01-01T00:00:00",
                    "Total": 123.45678,
                    "Yesterday": 1.23456,
                    "Today": 0.56789,
                    "Power": 45.001,
                    "ApparentPower": 50.000,
                    "ReactivePower": 10.000,
                    "Factor": 0.9,
                    "Voltage": 229.987,
                    "Current": 0.196
                }
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        let energy = response.energy().unwrap();

        assert_abs_diff_eq!(energy.power.unwrap(), 45.001, epsilon = 0.0001);
        assert_abs_diff_eq!(energy.voltage.unwrap(), 229.987, epsilon = 0.001);
        assert_abs_diff_eq!(energy.current.unwrap(), 0.196, epsilon = 0.001);
        assert_abs_diff_eq!(energy.total.unwrap(), 123.456, epsilon = 0.001);
        assert_abs_diff_eq!(energy.factor.unwrap(), 0.9, epsilon = 0.01);
    }

    #[test]
    fn parse_energy_response_1() {
        let json = r#"{
            "StatusSNS": {
                "Time": "2024-01-01T12:00:00",
                "ENERGY": {
                    "TotalStartTime": "2023-01-01T00:00:00",
                    "Total": 123.456,
                    "Yesterday": 1.234,
                    "Today": 0.567,
                    "Power": 45,
                    "ApparentPower": 50,
                    "ReactivePower": 10,
                    "Factor": 0.9,
                    "Voltage": 230,
                    "Current": 0.196
                }
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        let energy = response.energy().unwrap();

        assert_abs_diff_eq!(energy.power.unwrap(), 45.0, epsilon = f32::EPSILON);
        assert_abs_diff_eq!(energy.voltage.unwrap(), 230.0, epsilon = f32::EPSILON);
        assert_abs_diff_eq!(energy.current.unwrap(), 0.196, epsilon = 0.001);
        assert_abs_diff_eq!(energy.total.unwrap(), 123.456, epsilon = 0.01);
        assert_abs_diff_eq!(energy.factor.unwrap(), 0.9, epsilon = 0.01);
    }

    #[test]
    fn energy_helper_methods_0() {
        let energy = EnergyData {
            total_start_time: None,
            total: Some(100.0),
            yesterday: Some(2.0),
            today: Some(1.0),
            power: Some(100.0),
            apparent_power: Some(110.0),
            reactive_power: Some(20.0),
            factor: Some(0.9),
            voltage: Some(230.0),
            current: Some(0.435),
            frequency: None,
        };

        assert_eq!(energy.is_consuming(), Some(true));
        assert_abs_diff_eq!(energy.power_factor_percent().unwrap(), 90.0, epsilon = 0.01);

        // 100W * 24h / 1000 = 2.4 kWh/day
        // 2.4 kWh * 0.15€/kWh = 0.36€/day
        let cost = energy.estimated_daily_cost(0.15).unwrap();
        assert_abs_diff_eq!(cost, 0.36, epsilon = 0.01);
    }

    #[test]
    fn energy_helper_methods_1() {
        let energy = EnergyData {
            total_start_time: None,
            total: Some(100.0),
            yesterday: Some(2.0),
            today: Some(1.0),
            power: Some(100.001),
            apparent_power: Some(110.002),
            reactive_power: Some(20.003),
            factor: Some(0.9),
            voltage: Some(230.004),
            current: Some(0.435),
            frequency: None,
        };

        assert_eq!(energy.is_consuming(), Some(true));
        assert!((energy.power_factor_percent().unwrap() - 90.0).abs() < f32::EPSILON);

        // 100W * 24h / 1000 = 2.4 kWh/day
        // 2.4 kWh * 0.15€/kWh = 0.36€/day
        let cost = energy.estimated_daily_cost(0.15).unwrap();
        assert!((cost - 0.36).abs() < 0.01);
    }

    #[test]
    fn parse_direct_energy_0() {
        let json = r#"{
            "ENERGY": {
                "Total": 50.0,
                "Yesterday": 1.0,
                "Today": 0.5,
                "Power": 25,
                "Voltage": 120,
                "Current": 0.208
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        assert_eq!(response.power(), Some(25.0));
        assert_eq!(response.voltage(), Some(120.0));
    }

    #[test]
    fn parse_direct_energy_1() {
        let json = r#"{
            "ENERGY": {
                "Total": 50.012,
                "Yesterday": 1.123,
                "Today": 0.567,
                "Power": 25.987,
                "Voltage": 120.555,
                "Current": 0.20868
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        assert_abs_diff_eq!(response.power().unwrap(), 25.987, epsilon = 0.001);
        assert_abs_diff_eq!(response.voltage().unwrap(), 120.555, epsilon = 0.001);
    }

    #[test]
    fn response_helper_methods_0() {
        let json = r#"{
            "StatusSNS": {
                "ENERGY": {
                    "Total": 100.0,
                    "Yesterday": 2.0,
                    "Today": 1.5,
                    "Power": 50,
                    "Voltage": 230,
                    "Current": 0.217
                }
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();

        assert_eq!(response.power(), Some(50.0));
        assert_eq!(response.voltage(), Some(230.0));
        assert_abs_diff_eq!(response.current().unwrap(), 0.217, epsilon = 0.001);
        assert_abs_diff_eq!(response.total_energy().unwrap(), 100.0, epsilon = 0.01);
        assert_abs_diff_eq!(response.today_energy().unwrap(), 1.5, epsilon = 0.01);
        assert_abs_diff_eq!(response.yesterday_energy().unwrap(), 2.0, epsilon = 0.01);
    }

    #[test]
    fn response_helper_methods_1() {
        let json = r#"{
            "StatusSNS": {
                "ENERGY": {
                    "Total": 100.012,
                    "Yesterday": 2.123,
                    "Today": 1.234,
                    "Power": 50.345,
                    "Voltage": 230.456,
                    "Current": 0.21789
                }
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();

        assert_abs_diff_eq!(response.power().unwrap(), 50.345, epsilon = 0.001);
        assert_abs_diff_eq!(response.voltage().unwrap(), 230.456, epsilon = 0.001);
        assert_abs_diff_eq!(response.current().unwrap(), 0.21789, epsilon = 0.001);
        assert_abs_diff_eq!(response.total_energy().unwrap(), 100.012, epsilon = 0.001);
        assert_abs_diff_eq!(response.today_energy().unwrap(), 1.234, epsilon = 0.001);
        assert_abs_diff_eq!(response.yesterday_energy().unwrap(), 2.123, epsilon = 0.001);
    }

    #[test]
    fn parse_energy_with_frequency() {
        let json = r#"{
            "StatusSNS": {
                "Time": "2024-01-01T12:00:00",
                "ENERGY": {
                    "Total": 10.0,
                    "Yesterday": 1.0,
                    "Today": 0.5,
                    "Power": 60,
                    "Voltage": 230,
                    "Current": 0.26,
                    "Frequency": 50.1
                }
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        let energy = response.energy().unwrap();

        assert_abs_diff_eq!(energy.frequency.unwrap(), 50.1, epsilon = 0.01);
    }

    #[test]
    fn parse_energy_without_frequency_yields_none() {
        let json = r#"{
            "StatusSNS": {
                "Time": "2024-01-01T12:00:00",
                "ENERGY": {
                    "Total": 10.0,
                    "Yesterday": 1.0,
                    "Today": 0.5,
                    "Power": 60,
                    "Voltage": 12,
                    "Current": 5.0
                }
            }
        }"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        let energy = response.energy().unwrap();

        assert!(energy.frequency.is_none());
    }

    #[test]
    fn a_missing_value_is_not_zero() {
        let json = r#"{"StatusSNS":{"ENERGY":{"Power":0}}}"#;

        let response: EnergyResponse = serde_json::from_str(json).unwrap();
        let energy = response.energy().unwrap();

        assert_eq!(response.power(), Some(0.0));
        assert_eq!(energy.is_consuming(), Some(false));
        assert_eq!(response.total_energy(), None);
        assert_eq!(response.voltage(), None);
        assert_eq!(energy.power_factor_percent(), None);
    }
}
