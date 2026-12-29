// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reading of the `ENERGY` object sent by Tasmota.

use serde::Deserialize;
use serde_json::Value;

use crate::types::TasmotaDateTime;

/// Measurements of a whole device, read from the `ENERGY` object.
///
/// A device with several meters sends a list instead of a number for some
/// values. Powers, currents and energies are then added up. The voltage and the
/// frequency are those of the first meter. The power factor is computed from
/// the total powers.
///
/// A value that is missing or cannot be read is `None`, and does not prevent
/// the others from being read. A list is only used if all of it can be read: a
/// partial sum would pass for a real one.
#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(from = "RawEnergy")]
pub(crate) struct EnergyMeasurements {
    pub(crate) total_start_time: Option<String>,
    pub(crate) total: Option<f32>,
    pub(crate) yesterday: Option<f32>,
    pub(crate) today: Option<f32>,
    pub(crate) power: Option<f32>,
    pub(crate) apparent_power: Option<f32>,
    pub(crate) reactive_power: Option<f32>,
    pub(crate) factor: Option<f32>,
    pub(crate) voltage: Option<f32>,
    pub(crate) current: Option<f32>,
    pub(crate) frequency: Option<f32>,
}

/// The `ENERGY` object as sent. A missing value is `Null`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawEnergy {
    total_start_time: Value,
    total: Value,
    yesterday: Value,
    today: Value,
    power: Value,
    apparent_power: Value,
    reactive_power: Value,
    factor: Value,
    voltage: Value,
    current: Value,
    frequency: Value,
}

impl From<RawEnergy> for EnergyMeasurements {
    fn from(raw: RawEnergy) -> Self {
        let sum = |name, value| read::<Measurement>(name, value).and_then(|m| m.sum());
        let first = |name, value| read::<Measurement>(name, value).and_then(|m| m.first());

        let power = sum("Power", raw.power);
        let apparent_power = sum("ApparentPower", raw.apparent_power);
        let factor = match read("Factor", raw.factor) {
            Some(Measurement::Device(factor)) => Some(factor),
            Some(Measurement::Meters(_)) => power
                .zip(apparent_power)
                .map(|(power, apparent)| power_factor(power, apparent)),
            None => None,
        };
        Self {
            // Checked here, so that an invalid date is reported like any other value.
            total_start_time: read::<TasmotaDateTime>(
                "TotalStartTime",
                raw.total_start_time.clone(),
            )
            .and_then(|_| read("TotalStartTime", raw.total_start_time)),
            total: sum("Total", raw.total),
            yesterday: sum("Yesterday", raw.yesterday),
            today: sum("Today", raw.today),
            power,
            apparent_power,
            reactive_power: sum("ReactivePower", raw.reactive_power),
            factor,
            voltage: first("Voltage", raw.voltage),
            current: sum("Current", raw.current),
            frequency: first("Frequency", raw.frequency),
        }
    }
}

/// A value measured for the whole device, or by each of its meters.
#[derive(Deserialize)]
#[serde(untagged)]
enum Measurement {
    Device(f32),
    Meters(Vec<f32>),
}

impl Measurement {
    fn sum(&self) -> Option<f32> {
        match self {
            Self::Device(value) => Some(*value),
            Self::Meters(values) if values.is_empty() => None,
            Self::Meters(values) => Some(values.iter().sum()),
        }
    }

    fn first(&self) -> Option<f32> {
        match self {
            Self::Device(value) => Some(*value),
            Self::Meters(values) => values.first().copied(),
        }
    }
}

/// Reads a value. A missing one is normal, but not one that cannot be read.
fn read<T: serde::de::DeserializeOwned>(name: &str, value: Value) -> Option<T> {
    if value.is_null() {
        return None;
    }
    serde_json::from_value(value)
        .inspect_err(|_| tracing::warn!(name, "Ignoring an energy value that cannot be read"))
        .ok()
}

/// Returns the active part of the apparent power, 0 without any power.
fn power_factor(power: f32, apparent_power: f32) -> f32 {
    if apparent_power > 0.0 {
        // Rounded values can give slightly more than 1.
        (power / apparent_power).min(1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use approx::assert_abs_diff_eq;

    use super::*;

    fn parse(json: &str) -> EnergyMeasurements {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_single_meter_is_read_as_sent() {
        let energy = parse(
            r#"{"TotalStartTime":"2024-01-01T00:00:00","Total":3.5,"Yesterday":0.5,"Today":0.25,
                "Power":100,"ApparentPower":200,"ReactivePower":173,"Factor":0.75,
                "Voltage":230,"Current":0.5,"Frequency":50}"#,
        );

        let expected = EnergyMeasurements {
            total_start_time: Some("2024-01-01T00:00:00".to_string()),
            total: Some(3.5),
            yesterday: Some(0.5),
            today: Some(0.25),
            power: Some(100.0),
            apparent_power: Some(200.0),
            reactive_power: Some(173.0),
            factor: Some(0.75),
            voltage: Some(230.0),
            current: Some(0.5),
            frequency: Some(50.0),
        };
        assert_eq!(energy, expected);
    }

    #[test]
    fn several_meters_give_the_whole_device() {
        let energy = parse(
            r#"{"Total":[1.5,2],"Yesterday":[0.5,0.25],"Today":[0.25,0.5],
                "Power":[12,30],"ApparentPower":[20,40],"ReactivePower":[16,26],
                "Factor":[0.6,0.75],"Voltage":[230,231],"Current":[0.25,0.5],
                "Frequency":[50,49]}"#,
        );

        assert_eq!(energy.total, Some(3.5));
        assert_eq!(energy.yesterday, Some(0.75));
        assert_eq!(energy.today, Some(0.75));
        assert_eq!(energy.power, Some(42.0));
        assert_eq!(energy.apparent_power, Some(60.0));
        assert_eq!(energy.reactive_power, Some(42.0));
        assert_abs_diff_eq!(energy.factor.unwrap(), 0.7, epsilon = 0.001);
        assert_eq!(energy.voltage, Some(230.0));
        assert_eq!(energy.current, Some(0.75));
        assert_eq!(energy.frequency, Some(50.0));
    }

    #[test]
    fn an_invalid_start_time_is_absent() {
        let energy = parse(r#"{"TotalStartTime":"yesterday","Total":3.5}"#);

        assert_eq!(energy.total_start_time, None);
        assert_eq!(energy.total, Some(3.5));
    }

    #[test]
    fn the_factor_of_several_meters_needs_both_powers() {
        assert_eq!(parse(r#"{"Factor":[1,1],"Power":[1,2]}"#).factor, None);

        let idle = parse(r#"{"Factor":[0,0],"Power":[0,0],"ApparentPower":[0,0]}"#);
        assert_eq!(idle.factor, Some(0.0));
    }

    #[test]
    fn an_unreadable_value_is_absent_and_keeps_the_others() {
        for unreadable in ["\"?\"", "{}", "[]", "[12,null]", "[12,\"?\"]"] {
            let energy = parse(&format!(
                r#"{{"TotalStartTime":7,"Total":{unreadable},"Voltage":{unreadable},"Power":5}}"#
            ));

            let expected = EnergyMeasurements {
                power: Some(5.0),
                ..EnergyMeasurements::default()
            };
            assert_eq!(energy, expected, "with {unreadable}");
        }
    }
}
