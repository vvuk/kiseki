// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How a motor's driver is reached: the route of one entry of the build-time
//! driver table (`docs/driver-table-proposal.md` section 2.1). The build
//! script renders one per motor as `board::DRIVER_ROUTE`; the firmware's
//! driver task dispatches on it (slice 2). fw-core never sees routes.

/// The transport of a motor's register-bus driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Route {
    /// No register-bus driver (plain STEP/DIR, or an unused motor).
    None = 0,
    /// The board's UART driver bus (STM32G0).
    Uart = 1,
    /// The motor's own single-wire line, its comm pin (STM32H7).
    Line = 2,
    /// The image's SPI bus; the chip select is the soldered driver's `cs=`
    /// or the socket's comm pin.
    Spi = 3,
}
