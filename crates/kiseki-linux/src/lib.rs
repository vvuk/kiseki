// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A Kiseki device that is a process of the Linux host.
//!
//! Some printers wire a sensor to the host computer itself: the Sovol SV06
//! ACE's bed accelerometer is on the SPI pins of its built-in Linux host.
//! This crate is the device for such a sensor. It runs the firmware core
//! (`kiseki-fw-core`) and the firmware's own sampling task
//! (`kiseki_fw_support::accel_task`) as a board's image does, on the host's
//! clock and the host's `/dev/spidev*`, and speaks the ordinary protocol,
//! so nothing above the link knows the difference.
//!
//! * [`Spec`]: what the device is, as command-line arguments.
//! * [`start`]: the daemon's side. It runs a program with the arguments
//!   [`Spec::args`] and one end of a socket pair as its standard input, and
//!   returns the other end's link.
//! * [`run_from_args`]: the process's side, on that socket.
//! * [`serve`]: the device itself, on any link, clock and SPI device.
//!
//! The device lives exactly as long as its link: when the daemon closes
//! the socket or dies, the process ends.
#![forbid(unsafe_code)]

mod device;
mod process;
mod spec;
#[cfg(target_os = "linux")]
mod spidev_bus;

pub use device::{MOTION_TICK_US, TICK_HZ, serve};
pub use process::{run_from_args, start};
pub use spec::{AccelSpec, Spec};

/// The SPI device trait a sensor is read through ([`serve`]).
pub use kiseki_fw_support::accel_task::spi;
