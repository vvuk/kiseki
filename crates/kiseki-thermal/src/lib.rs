// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kiseki thermal maths (host side; std, no I/O, no clock).
//!
//! * [`sensor`]: sensor curves (NTC beta, Steinhart-Hart, datasheet tables;
//!   PT1000 by Callendar-Van Dusen) and the ADC divider that maps
//!   temperatures to the raw units the device reports.
//! * [`control`]: the [`control::Controller`] trait, bang-bang and the
//!   model-based controller.
//! * [`cooling`]: the cooling-fan law (keep a sensor below a target).
//! * [`model`]: the lumped thermal model and its identification from a
//!   calibration run.
//! * [`monitor`]: host-side runaway rules in °C.
//! * [`pid`]: the PID controller and its relay calibration.
//! * [`plant`]: the simulated heater/block/sensor plant used by the
//!   simulator and the controller tests.
//! * [`tune`]: the model calibration's run.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod control;
pub mod cooling;
pub mod model;
pub mod monitor;
pub mod pid;
pub mod plant;
pub mod sensor;
pub mod tune;
