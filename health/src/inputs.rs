// SPDX-FileCopyrightText: The halogenOS Project
// SPDX-License-Identifier: Apache-2.0

//! The two charging inputs are the USB port and the wireless receiver. This module determines
//! which of them Drain switches off.

use charge_limit_hal::{
    describe,
    sysfs::{Attribute, Switch, WriteOnlySwitch},
    AppliedMode, ChargeMode, Error, SetReason,
};
use log::error;

/// The name of the wireless power supply, or the path of the sysfs node given as argument. The
/// kernel uses the name both in uevents of the supply and as its directory in sysfs.
macro_rules! wireless_supply {
    () => {
        "wireless"
    };
    ($node:literal) => {
        concat!("/sys/class/power_supply/", wireless_supply!(), "/", $node)
    };
}

/// The name of the wireless power supply in its uevents.
const WIRELESS_SUPPLY: &str = wireless_supply!();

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
    /// goes offline now counts as a link ended by the switch. The firmware is expected to report the
    /// link through a uevent of the wireless supply, and a reading on another uevent can come
    /// before the switch took effect. Only a reading on a wireless uevent leaves this state. The
    /// driver sends a wireless uevent for every wireless status notification of the firmware
    /// (`handle_notification` in `qti_battery_charger.c`), so a uevent from before the switch can
    /// still lead to a reading that comes too early.
    LinkUnchecked,
    /// The receiver is off, and a reading with the receiver off showed the pad online with no
    /// current flowing from it. A pad that goes offline now counts as the phone leaving the pad.
    LinkKept,
    /// Switching the receiver off ended the pad link or did not stop the current from the pad, or
    /// the pad could not be read. The receiver is on, and Drain uses Hold until the phone leaves
    /// the pad.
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

    /// Whether a call for `reason` reads the pad.
    fn reads_pad_on(self, reason: &SetReason) -> bool {
        !matches!(self, Self::LinkUnchecked)
            || matches!(reason, SetReason::PowerSupply(name) if name == WIRELESS_SUPPLY)
    }

    const fn switches_receiver_off(self) -> bool {
        matches!(self, Self::LinkUnchecked | Self::LinkKept)
    }

    /// What the charger does in `mode` with the pad in this state. The pad powers the phone without
    /// charging it where Drain uses Hold, and counts as present only while the pad link exists with
    /// the receiver off.
    fn applied_mode(self, mode: ChargeMode) -> AppliedMode {
        match self {
            Self::UsesHold { pad_was_online: true } => AppliedMode::Hold,
            Self::LinkKept => AppliedMode::Drain { charger_present: true },
            Self::WaitsForPad | Self::LinkUnchecked | Self::UsesHold { pad_was_online: false } => {
                mode.into()
            }
        }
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
    /// `wls_st38_en` shows a register of the receiver when read, so the HAL knows the receiver
    /// only from what it last wrote. The first call writes it.
    receiver: WriteOnlySwitch,
    online: Attribute,
    current: Attribute,
    pad_drain: PadDrain,
}

impl WirelessInput {
    pub(crate) const fn new() -> Self {
        Self {
            receiver: WriteOnlySwitch::new("/sys/class/qcom-battery/wls_st38_en"),
            online: Attribute::new(wireless_supply!("online")),
            current: Attribute::new(wireless_supply!("current_now")),
            pad_drain: PadDrain::WaitsForPad,
        }
    }

    /// Switches the receiver off in Drain while a pad is online, and on otherwise. In Drain, a call
    /// reads whether the pad link still exists with the receiver off. In `LinkUnchecked`, only a
    /// call for a uevent of the wireless supply reads it. When the link does not exist, Drain uses
    /// Hold until the phone leaves the pad. Outside Drain, the call switches the receiver on
    /// without reading the pad. Returns what the charger does in `mode` with the Drain state on
    /// the pad after the call.
    pub(crate) fn set(
        &mut self,
        mode: ChargeMode,
        reason: &SetReason,
    ) -> Result<AppliedMode, Error> {
        let pad_drain = match mode {
            ChargeMode::Drain if self.pad_drain.reads_pad_on(reason) => {
                self.read_pad().map_or_else(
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
            }
            ChargeMode::Drain => self.pad_drain,
            ChargeMode::Charge | ChargeMode::Hold => PadDrain::WaitsForPad,
        };
        // `LinkUnchecked` means that the receiver is already off, so it is stored only after the
        // write. Every other state is stored before the write. After a failed write, the next call
        // then reads the pad in that state and tries the write again. So a state that switches the
        // receiver off is stored only with the receiver off.
        if !matches!(pad_drain, PadDrain::LinkUnchecked) {
            self.pad_drain = pad_drain;
        }
        self.receiver.set(!pad_drain.switches_receiver_off())?;
        self.pad_drain = pad_drain;
        Ok(pad_drain.applied_mode(mode))
    }

    fn read_pad(&self) -> Result<PadReading, Error> {
        let pad_online = is_online(&self.online)?;
        Ok(if !self.pad_drain.switches_receiver_off() {
            PadReading::WithReceiverOn { pad_online }
        } else if pad_online {
            PadReading::OnlineWithReceiverOff(PadCurrent(self.current.read()?))
        } else {
            PadReading::OfflineWithReceiverOff
        })
    }
}
