// SPDX-FileCopyrightText: The halogenOS Project
// SPDX-License-Identifier: Apache-2.0

//! The charger of the Nothing Phone (1) sets the charging switch of the battery and the switches for
//! the USB input and the wireless receiver. The `qti_battery_charger` driver provides these switches
//! in the battery class.

use charge_limit_hal::{describe, sysfs::Switch, ChargeMode, Charger, Error, SetReason};
use log::error;

use crate::inputs::{UsbInput, WirelessInput};

pub(crate) struct SpacewarCharger {
    /// Off sets the charge current into the battery to 0 on every input, cable and wireless.
    charging_enabled: Switch,
    usb_input: UsbInput,
    wireless_input: WirelessInput,
}

impl SpacewarCharger {
    pub(crate) const fn new() -> Self {
        Self {
            charging_enabled: Switch::new("/sys/class/qcom-battery/charging_enabled"),
            usb_input: UsbInput::new(),
            wireless_input: WirelessInput::new(),
        }
    }
}

impl Charger for SpacewarCharger {
    /// Sets the charging switch and then the inputs, also when one of them fails. Returns the first
    /// error and logs the others.
    fn set(&mut self, mode: ChargeMode, reason: &SetReason) -> Result<(), Error> {
        // The charging switch is set before the inputs. This order means leaving Drain for Hold never
        // charges in between.
        let results = [
            self.charging_enabled.set(mode == ChargeMode::Charge),
            self.usb_input.set(mode),
            self.wireless_input.set(mode, reason),
        ];
        let mut errors = results.into_iter().filter_map(Result::err);
        let first_error = errors.next();
        for other_error in errors {
            error!("Cannot set the charger to {mode:?}: {}", describe(&other_error));
        }
        first_error.map_or(Ok(()), Err)
    }
}
