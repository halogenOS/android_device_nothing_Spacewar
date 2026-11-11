// SPDX-FileCopyrightText: The halogenOS Project
// SPDX-License-Identifier: Apache-2.0

//! The charger of the Nothing Phone (1): the charging switch of the battery and the switch of the
//! USB input, both in the battery class that the `qti_battery_charger` driver provides.

use charge_limit_hal::{sysfs::Switch, ChargeMode, Charger, Error};
use log::error;

pub(crate) struct SpacewarCharger {
    /// Off sets the charge current into the battery to 0 on every input, cable and wireless.
    charging_enabled: Switch,
    usb_input: Switch,
}

impl SpacewarCharger {
    pub(crate) const fn new() -> Self {
        Self {
            charging_enabled: Switch::new("/sys/class/qcom-battery/charging_enabled"),
            usb_input: Switch::new("/sys/class/qcom-battery/usb_charger_en"),
        }
    }
}

impl Charger for SpacewarCharger {
    /// Sets the charging switch and then the USB input, also when the charging switch fails.
    /// Returns the first error and logs the other one.
    fn set(&mut self, mode: ChargeMode) -> Result<(), Error> {
        // The charging switch is set before the USB input, so leaving Drain for Hold never charges
        // in between.
        let charging = self.charging_enabled.set(mode == ChargeMode::Charge);
        let usb_input = self.usb_input.set(mode != ChargeMode::Drain);
        if let (Err(_), Err(usb_input_error)) = (&charging, &usb_input) {
            error!("Cannot set the USB input: {usb_input_error:?}");
        }
        charging.and(usb_input)
    }
}
