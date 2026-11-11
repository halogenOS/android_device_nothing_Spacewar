// SPDX-FileCopyrightText: The halogenOS Project
// SPDX-License-Identifier: Apache-2.0

//! Charge limit HAL of the Nothing Phone (1).

#![forbid(unsafe_code)]
#![deny(
    clippy::all,
    clippy::pedantic,
    unreachable_pub,
    unused_results,
    clippy::let_underscore_must_use
)]

mod charger;
mod inputs;

use std::process::ExitCode;

use crate::charger::SpacewarCharger;

fn main() -> ExitCode {
    charge_limit_hal::serve(SpacewarCharger::new())
}
