// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How a motor's driver is reached: the route of one entry of the build-time
//! driver table (`docs/driver-table-proposal.md` section 2.1). The build
//! script renders one per motor as `board::DRIVER_ROUTE`; the firmware's
//! one driver task (`kiseki-fw-stm32` `drivers.rs`) dispatches on it with
//! [`job_route`]. fw-core never sees routes.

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

impl Route {
    /// Whether a job of a chip that speaks SPI (`spi`: the job's
    /// `DriverKind::spi()`) can run on this route: SPI chips on
    /// [`Route::Spi`], UART chips on [`Route::Uart`] and [`Route::Line`],
    /// nothing on [`Route::None`].
    pub const fn carries(self, spi: bool) -> bool {
        match self {
            Route::None => false,
            Route::Uart | Route::Line => !spi,
            Route::Spi => spi,
        }
    }
}

/// The route a driver job for `motor` runs on: the table's route when it
/// carries the job's chip (`spi`), else `None` (the job is answered
/// `NoBus`): a motor past the table, a motor without an entry, or a chip
/// the route cannot carry (e.g. a TMC2209 attached to a socket whose table
/// entry is an SPI module). While `kiseki/driver/attach` exists (driver
/// table slice 2), the job's chip comes from the attach for socket motors,
/// so the check is not redundant.
pub fn job_route(routes: &[Route], motor: u8, spi: bool) -> Option<Route> {
    routes
        .get(usize::from(motor))
        .copied()
        .filter(|r| r.carries(spi))
}

/// The transports of one device's driver task, one method per route; each
/// runs `job` on the transport of `motor` (the motor's UART address, line
/// or chip select) and answers as the transport does. A transport the
/// image does not build answers `NoBus`.
#[allow(async_fn_in_trait)]
pub trait Transports<J> {
    /// Run `job` of `motor` on the UART driver bus.
    async fn uart(&mut self, motor: usize, job: &J) -> Result<u32, kiseki_proto::DriverError>;
    /// Run `job` of `motor` on its own line.
    async fn line(&mut self, motor: usize, job: &J) -> Result<u32, kiseki_proto::DriverError>;
    /// Run `job` of `motor` on the SPI bus with its chip select.
    async fn spi(&mut self, motor: usize, job: &J) -> Result<u32, kiseki_proto::DriverError>;
}

/// Run `job` of `motor` (a chip that speaks SPI when `spi`) on the
/// transport `routes` names for it; `NoBus` when it names none
/// ([`job_route`]). The firmware's driver task calls this; the route ->
/// transport and motor mapping is host-tested here.
pub async fn dispatch<J>(
    t: &mut impl Transports<J>,
    routes: &[Route],
    motor: u8,
    spi: bool,
    job: &J,
) -> Result<u32, kiseki_proto::DriverError> {
    let m = usize::from(motor);
    match job_route(routes, motor, spi) {
        Some(Route::Uart) => t.uart(m, job).await,
        Some(Route::Line) => t.line(m, job).await,
        Some(Route::Spi) => t.spi(m, job).await,
        Some(Route::None) | None => Err(kiseki_proto::DriverError::NoBus),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_proto::DriverError;

    /// Records which transport ran for which motor.
    #[derive(Default)]
    struct Fake(Vec<(&'static str, usize)>);

    impl Transports<()> for Fake {
        async fn uart(&mut self, m: usize, _: &()) -> Result<u32, DriverError> {
            self.0.push(("uart", m));
            Ok(1)
        }
        async fn line(&mut self, m: usize, _: &()) -> Result<u32, DriverError> {
            self.0.push(("line", m));
            Ok(2)
        }
        async fn spi(&mut self, m: usize, _: &()) -> Result<u32, DriverError> {
            self.0.push(("spi", m));
            Ok(3)
        }
    }

    fn run(
        routes: &[Route],
        motor: u8,
        spi: bool,
    ) -> (Result<u32, DriverError>, Vec<(&'static str, usize)>) {
        let mut f = Fake::default();
        let r = {
            let mut fut = core::pin::pin!(super::dispatch(&mut f, routes, motor, spi, &()));
            let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
            let core::task::Poll::Ready(r) = fut.as_mut().poll(&mut cx) else {
                panic!("fake transports never pend");
            };
            r
        };
        (r, f.0)
    }

    /// Each route reaches its own transport with the job's motor index; a
    /// swapped arm or index fails here.
    #[test]
    fn transport_per_route_and_motor() {
        let t = [
            Route::Spi,
            Route::None,
            Route::Uart,
            Route::Line,
            Route::Line,
        ];
        assert_eq!(run(&t, 0, true), (Ok(3), vec![("spi", 0)]));
        assert_eq!(run(&t, 2, false), (Ok(1), vec![("uart", 2)]));
        assert_eq!(run(&t, 3, false), (Ok(2), vec![("line", 3)]));
        assert_eq!(run(&t, 4, false), (Ok(2), vec![("line", 4)]));
        // No transport runs for a refused job.
        for (m, spi) in [
            (0, false),
            (1, false),
            (1, true),
            (2, true),
            (3, true),
            (5, false),
        ] {
            assert_eq!(run(&t, m, spi), (Err(DriverError::NoBus), vec![]));
        }
    }

    /// Each route carries its chips only; a motor past the table or
    /// without an entry gets none.
    #[test]
    fn route_selection() {
        let t = [Route::Uart, Route::Line, Route::Spi, Route::None];
        assert_eq!(job_route(&t, 0, false), Some(Route::Uart));
        assert_eq!(job_route(&t, 0, true), None);
        assert_eq!(job_route(&t, 1, false), Some(Route::Line));
        assert_eq!(job_route(&t, 1, true), None);
        assert_eq!(job_route(&t, 2, true), Some(Route::Spi));
        assert_eq!(job_route(&t, 2, false), None);
        assert_eq!(job_route(&t, 3, false), None);
        assert_eq!(job_route(&t, 3, true), None);
        assert_eq!(job_route(&t, 4, false), None);
        assert_eq!(job_route(&t, u8::MAX, true), None);
        assert_eq!(job_route(&[], 0, false), None);
    }
}
