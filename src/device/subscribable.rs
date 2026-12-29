// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `Subscribable` implementations of the MQTT device types.

use crate::device::{DetachedDevice, Device};
use crate::protocol::SharedMqttClient;
use crate::state::{DeviceState, StateChange};
use crate::subscription::{EnergyData, Subscribable, SubscriptionId};
use crate::types::{ColorTemperature, Dimmer, HsbColor, PowerState, Scheme};

/// Implements `Subscribable` with the `callbacks` field of a type.
macro_rules! subscribe_through_callbacks {
    ($type:ty) => {
        impl Subscribable for $type {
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
    };
}

subscribe_through_callbacks!(Device<SharedMqttClient>);
subscribe_through_callbacks!(DetachedDevice);
