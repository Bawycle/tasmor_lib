// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which part of a color light is in use.

/// Which LEDs of a light with color and white channels are lit.
///
/// Such a light always reports a color and a white temperature, even though it
/// normally uses only one of them. This tells which one to show.
///
/// The mode is kept when the light is switched off: it is the one the light will
/// use when it is switched on again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum LightMode {
    /// The color LEDs, as described by the HSB color.
    Color,
    /// The white LEDs, as described by the color temperature.
    White,
    /// Both at once. Tasmota lights them separately by default; this requires
    /// `SetOption37` or a color set for each channel.
    Both,
}
