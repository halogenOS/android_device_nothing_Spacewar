// SPDX-FileCopyrightText: The halogenOS Project
// SPDX-License-Identifier: Apache-2.0

//! The two charging inputs are the USB port and the wireless receiver. This module determines
//! which of them Drain switches off.

use charge_limit_hal::{
    describe,
    sysfs::{Attribute, Switch},
    ChargeMode, Error,
};
use log::error;

/// Reads whether a power supply is online, which its `online` node shows with a number other than
/// 0.
fn is_online(online: &Attribute) -> Result<bool, Error> {
    Ok(online.read()? != 0)
}

/// Writes `on` to `switch` when it differs from `was_on`, the value read from the switch in the
/// same call.
fn write_on_change(switch: &Switch, was_on: bool, on: bool) -> Result<(), Error> {
    if was_on == on {
        Ok(())
    } else {
        switch.write(on)
    }
}

/// The USB input that powers the phone from a cable.
pub(crate) struct UsbInput {
    switch: Switch,
    online: Attribute,
}

impl UsbInput {
    pub(crate) const fn new() -> Self {
        Self {
            switch: Switch::new("/sys/class/qcom-battery/usb_charger_en"),
            online: Attribute::new("/sys/class/power_supply/usb/online"),
        }
    }

    /// Switches the input off in Drain while a cable is online. Once off, the input is on again
    /// only after Drain ends, whatever `online` reads with the input off.
    pub(crate) fn set(&self, mode: ChargeMode) -> Result<(), Error> {
        let input_on = self.switch.read()?;
        let input_off = mode == ChargeMode::Drain && (!input_on || is_online(&self.online)?);
        write_on_change(&self.switch, input_on, !input_off)
    }
}

/// What Drain does with the receiver while the phone lies on a pad. Each Drain starts in
/// `WaitsForPad`.
#[derive(Clone, Copy)]
enum PadDrain {
    /// The receiver is on. Drain switches it off once a pad is online.
    WaitsForPad,
    /// The receiver is off, and no reading with the receiver off has shown the pad yet. A pad that
    /// goes offline now counts as a link ended by the switch.
    LinkUnchecked,
    /// The receiver is off, and a reading with the receiver off showed the pad online with no
    /// current flowing from it. A pad that goes offline now counts as the phone leaving the pad.
    LinkKept,
    /// Switching the receiver off ended the pad link or did not stop the current from the pad, the
    /// receiver read on again, or the pad could not be read. The receiver is on, and Drain uses
    /// Hold until the phone leaves the pad.
    UsesHold {
        /// Whether the pad was online at the last reading.
        pad_was_online: bool,
    },
}

impl PadDrain {
    /// The state after `reading`, taken in Drain.
    fn after(self, reading: PadReading) -> Self {
        let pad_online = reading.pad_online();
        match (self, reading) {
            (Self::WaitsForPad | Self::UsesHold { pad_was_online: true }, _) if !pad_online => {
                Self::WaitsForPad
            }
            (Self::WaitsForPad, _) => Self::LinkUnchecked,
            (Self::UsesHold { .. }, _) => Self::UsesHold { pad_was_online: pad_online },
            (Self::LinkKept, PadReading::OfflineWithReceiverOff) => Self::WaitsForPad,
            (_, PadReading::OnlineWithReceiverOff(current)) if !current.flows() => Self::LinkKept,
            _ => Self::UsesHold { pad_was_online: pad_online },
        }
    }

    const fn switches_receiver_off(self) -> bool {
        matches!(self, Self::LinkUnchecked | Self::LinkKept)
    }
}

/// The receiver and the pad, as read in Drain.
#[derive(Clone, Copy)]
enum PadReading {
    WithReceiverOn { pad_online: bool },
    OfflineWithReceiverOff,
    OnlineWithReceiverOff(PadCurrent),
}

impl PadReading {
    const fn pad_online(self) -> bool {
        matches!(self, Self::WithReceiverOn { pad_online: true } | Self::OnlineWithReceiverOff(_))
    }
}

/// The current from the pad, as `current_now` of the wireless supply reads it.
#[derive(Clone, Copy)]
struct PadCurrent(i32);

impl PadCurrent {
    /// A value above 0 is expected while current flows from the pad. The driver passes the value
    /// of the firmware through unchanged.
    const fn flows(self) -> bool {
        self.0 > 0
    }
}

/// The wireless receiver, which takes power from a Qi pad.
pub(crate) struct WirelessInput {
    receiver: Switch,
    online: Attribute,
    current: Attribute,
    pad_drain: PadDrain,
}

impl WirelessInput {
    pub(crate) const fn new() -> Self {
        Self {
            receiver: Switch::new("/sys/class/qcom-battery/wls_st38_en"),
            online: Attribute::new("/sys/class/power_supply/wireless/online"),
            current: Attribute::new("/sys/class/power_supply/wireless/current_now"),
            pad_drain: PadDrain::WaitsForPad,
        }
    }

    /// Switches the receiver off in Drain while a pad is online, and on otherwise. In Drain, each
    /// call reads whether the pad link still exists with the receiver off. When it does not, Drain
    /// uses Hold until the phone leaves the pad. Outside Drain, the call reads only the receiver.
    pub(crate) fn set(&mut self, mode: ChargeMode) -> Result<(), Error> {
        let receiver_on = self.receiver.read()?;
        let pad_drain = if mode == ChargeMode::Drain {
            self.read_pad(receiver_on).map_or_else(
                |error| {
                    error!(
                        "Cannot read the pad, using Hold until the phone leaves it: {}",
                        describe(&error)
                    );
                    // The pad counts as offline. The pad session then ends once the pad reads
                    // online and then offline.
                    PadDrain::UsesHold { pad_was_online: false }
                },
                |reading| self.pad_drain.after(reading),
            )
        } else {
            PadDrain::WaitsForPad
        };
        write_on_change(&self.receiver, receiver_on, !pad_drain.switches_receiver_off())?;
        // A failed write leaves the state unchanged. The next call then tries the same change
        // again.
        self.pad_drain = pad_drain;
        Ok(())
    }

    fn read_pad(&self, receiver_on: bool) -> Result<PadReading, Error> {
        let pad_online = is_online(&self.online)?;
        Ok(if receiver_on {
            PadReading::WithReceiverOn { pad_online }
        } else if pad_online {
            PadReading::OnlineWithReceiverOff(PadCurrent(self.current.read()?))
        } else {
            PadReading::OfflineWithReceiverOff
        })
    }
}
