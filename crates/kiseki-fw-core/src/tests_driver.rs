// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Motor enable and the driver register bus.
extern crate std;
use super::*;
use std::vec::Vec;

const BUF: usize = 255;

#[derive(Default, Debug)]
struct Mock {
    now: Tick,
    /// (motor, on) for every `set_enabled` call.
    enables: Vec<(u8, bool)>,
    /// A motor this image does not drive (inert slot), if any.
    unavailable: Option<u8>,
    /// No socket comm lines at all.
    no_line: bool,
    /// The socket lines have no SPI bus (no SPI module can be attached).
    no_spi: bool,
}

impl Clock for Mock {
    fn now(&self) -> Tick {
        self.now
    }
}
impl Pins for Mock {
    fn pin_count(&self) -> u8 {
        1
    }
    fn toggle(&mut self, _pin: u8) {}
    fn input_count(&self) -> u8 {
        1
    }
    fn read_input(&mut self, _i: u8) -> bool {
        false
    }
    fn configure_input(&mut self, _i: u8, _pull: Option<InputPull>) -> bool {
        true
    }
}
impl StepOutput for Mock {
    fn step(&mut self, _motor: u8, _steps: i32) {}
    fn set_enabled(&mut self, motor: u8, on: bool) {
        self.enables.push((motor, on));
    }
    fn driver(&self, motor: u8) -> Option<DriverInfo> {
        // Motor 0 has a TMC2209 at address 2; motor 1 is plain STEP/DIR.
        (motor == 0).then_some(DriverInfo {
            kind: DriverKind::Tmc2209,
            address: 2,
            configured: false,
        })
    }
    fn motor_available(&self, motor: u8) -> bool {
        self.unavailable != Some(motor)
    }
    fn comm_line(&self, motor: u8) -> bool {
        // Motor 1's socket has a dedicated line; motor 0 (board driver)
        // claims one too, to prove the board driver wins.
        motor <= 1 && !self.no_line
    }
    fn comm_spi(&self, _motor: u8) -> bool {
        !self.no_spi
    }
}
impl DeviceIdentity for Mock {}
impl crate::EddyProbes for Mock {}
impl crate::Leds for Mock {}
impl crate::Accelerometers for Mock {}
impl Thermal for Mock {}
impl Sensors for Mock {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}

/// A HAL that keeps every default method.
#[derive(Default, Debug)]
struct Plain;
impl Clock for Plain {
    fn now(&self) -> Tick {
        0
    }
}
impl Pins for Plain {
    fn pin_count(&self) -> u8 {
        0
    }
    fn toggle(&mut self, _pin: u8) {}
}
impl StepOutput for Plain {
    fn step(&mut self, _motor: u8, _steps: i32) {}
}
impl DeviceIdentity for Plain {}
impl crate::EddyProbes for Plain {}
impl crate::Leds for Plain {}
impl crate::Accelerometers for Plain {}
impl Thermal for Plain {}
impl Sensors for Plain {
    fn sensor_count(&self) -> u8 {
        0
    }
    fn read(&mut self, _s: u8) -> u16 {
        0
    }
}

struct Out(Vec<Vec<u8>>, [u8; BUF]);
impl Outbox for Out {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        Ok(&mut self.1)
    }
    fn commit(&mut self, len: usize) {
        self.0.push(self.1[..len].to_vec());
    }
}
fn out() -> Out {
    Out(Vec::new(), [0; BUF])
}

impl Out {
    /// Take the only message with `key` (others, e.g. faults, are
    /// dropped); returns (seq, body).
    fn one<T: for<'a> serde::Deserialize<'a>>(&mut self, key: WireKey) -> (VarSeq, T) {
        let mut found: Vec<Vec<u8>> = self
            .0
            .drain(..)
            .filter(|m| split(m).unwrap().0.key == key)
            .collect();
        assert_eq!(found.len(), 1, "expected one message");
        let m = found.remove(0);
        let (h, b) = split(&m).unwrap();
        (h.seq_no, decode::<T>(b).unwrap())
    }
}

type Dev = Device<Mock, 2, 4, 1>;

fn cfg() -> Config {
    Config {
        board_hash: 0,
        link: LinkKind::Virtual,
        tick_rate_hz: 1_000_000,
        motion_tick_ticks: 10,
        max_segment_order: 3,
        max_message: BUF as u16,
        max_steps_per_tick: 8,
        bootloader: BootloaderKind::Simulated,
        reset_cause: ResetCause::default(),
        watchdog: false,
        bench: false,
    }
}

fn dev() -> Dev {
    let mut d = Device::new(Mock::default(), cfg());
    d.hal_mut().now = 500;
    d
}

fn send<T: Serialize>(d: &mut Dev, out: &mut Out, key: WireKey, seq: u8, body: &T) {
    let mut buf = [0u8; BUF];
    let n = encode(&mut buf, key, seq, body).unwrap();
    d.handle(&buf[..n], out);
}

/// Write one register (job run with success) and mark motor 0 configured.
fn configure(d: &mut Dev) {
    assert_eq!(write_reg(d, 0x00, 0x1C0), Ok(0x1C0));
    assert_eq!(set_configured(d, 0, true), Ok(()));
}

fn write_reg(d: &mut Dev, reg: u8, value: u32) -> DriverRegResult {
    let mut o = out();
    send(
        d,
        &mut o,
        DriverRegEp::REQ_ID,
        9,
        &DriverReg {
            motor: 0,
            reg,
            write: Some(value),
        },
    );
    if let Some(job) = d.take_driver_job() {
        d.finish_driver_job(Ok(job.write.unwrap_or(0)), &mut o);
    }
    o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1
}

fn set_configured(d: &mut Dev, motor: u8, configured: bool) -> ConfiguredResult {
    let mut o = out();
    send(
        d,
        &mut o,
        DriverConfiguredEp::REQ_ID,
        1,
        &DriverConfigured { motor, configured },
    );
    o.one::<ConfiguredResult>(DriverConfiguredEp::RESP_ID).1
}

fn enable(d: &mut Dev, motor: u8, on: bool) -> EnableResult {
    let mut o = out();
    send(
        d,
        &mut o,
        MotorEnableEp::REQ_ID,
        1,
        &MotorEnable { motor, enable: on },
    );
    o.one::<EnableResult>(MotorEnableEp::RESP_ID).1
}

fn start(d: &mut Dev, motor: u8, at: Tick) -> EnqueueResult {
    let mut o = out();
    let s = StreamStart {
        motor,
        seq: 0,
        start: at,
        end: false,
        segment: WireSegment {
            duration: 10,
            d1: 0,
            d2: 0,
            d3: 0,
        },
    };
    send(d, &mut o, StartStream::REQ_ID, 1, &s);
    o.one::<EnqueueResult>(StartStream::RESP_ID).1
}

#[test]
fn drivers_start_released_and_start_is_refused() {
    let mut d = dev();
    assert!(!d.motor_enabled(0) && !d.motor_enabled(1));
    assert!(d.hal().enables.is_empty(), "no pin touched at boot");
    assert_eq!(
        start(&mut d, 0, 1000),
        Err(EnqueueError::DriverUnconfigured)
    );
    configure(&mut d);
    assert_eq!(start(&mut d, 0, 1000), Err(EnqueueError::MotorDisabled));
    // Position reports the state.
    let mut o = out();
    send(
        &mut d,
        &mut o,
        Position::REQ_ID,
        1,
        &GetPosition { motor: 0 },
    );
    let p = o.one::<PositionResult>(Position::RESP_ID).1.unwrap();
    assert!(!p.enabled);
}

#[test]
fn enable_disable_and_idempotence() {
    let mut d = dev();
    configure(&mut d);
    assert_eq!(
        enable(&mut d, 0, true),
        Ok(EnableAck {
            since: 500,
            enabled: true
        })
    );
    d.hal_mut().now = 700;
    // Repeating keeps the original tick and does not touch the pin again.
    assert_eq!(
        enable(&mut d, 0, true),
        Ok(EnableAck {
            since: 500,
            enabled: true
        })
    );
    assert_eq!(d.hal().enables, [(0, true)]);
    assert!(start(&mut d, 0, 1000).is_ok());
    // Busy motor cannot be released.
    assert_eq!(enable(&mut d, 0, false), Err(EnableError::Busy));
    assert_eq!(enable(&mut d, 7, true), Err(EnableError::NoSuchMotor));
    // Halt stops the stream but keeps the driver energised (Z must hold).
    d.halt();
    assert!(d.motor_enabled(0));
    assert_eq!(
        enable(&mut d, 0, false),
        Ok(EnableAck {
            since: 700,
            enabled: false
        })
    );
    assert_eq!(d.hal().enables, [(0, true), (0, false)]);
}

#[test]
fn faults_keep_enable_but_refuse_new_enables_shutdown_releases() {
    let mut d = dev();
    configure(&mut d);
    enable(&mut d, 0, true).unwrap();
    d.raise_fault(Fault {
        source: FaultSource::System,
        code: FaultCode::Late,
        severity: Severity::StopMotion,
        tick: 0,
        detail: 0,
    });
    assert!(d.motor_enabled(0), "StopMotion keeps holding torque");
    assert_eq!(enable(&mut d, 1, true), Err(EnableError::Faulted));
    // Disable is always allowed.
    assert!(enable(&mut d, 0, false).is_ok());
    enable(&mut d, 0, true).unwrap_err();
    d.clear_fault();
    enable(&mut d, 0, true).unwrap();
    enable(&mut d, 1, true).unwrap();
    d.raise_fault(Fault {
        source: FaultSource::System,
        code: FaultCode::Late,
        severity: Severity::Shutdown,
        tick: 0,
        detail: 0,
    });
    assert!(!d.motor_enabled(0) && !d.motor_enabled(1));
    assert_eq!(
        &d.hal().enables[d.hal().enables.len() - 2..],
        &[(0, false), (1, false)]
    );
}

#[test]
fn driver_info() {
    let mut d = dev();
    for (motor, want) in [
        (
            0u8,
            Ok(DriverInfo {
                kind: DriverKind::Tmc2209,
                address: 2,
                configured: false,
            }),
        ),
        (1, Err(DriverError::NoBus)),
        (2, Err(DriverError::NoSuchMotor)),
    ] {
        let mut o = out();
        send(&mut d, &mut o, DriverInfoEp::REQ_ID, 1, &motor);
        assert_eq!(o.one::<DriverInfoResult>(DriverInfoEp::RESP_ID).1, want);
    }
}

#[test]
fn driver_job_lifecycle() {
    let mut d = dev();
    let mut o = out();
    // Not answered right away.
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        42,
        &DriverReg {
            motor: 0,
            reg: 0x06,
            write: None,
        },
    );
    assert!(o.0.is_empty(), "no reply before the job finishes");
    // A second request while one is pending is Busy, with its own seq.
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        43,
        &DriverReg {
            motor: 0,
            reg: 0x02,
            write: None,
        },
    );
    let (seq, r) = o.one::<DriverRegResult>(DriverRegEp::RESP_ID);
    assert_eq!((seq, r), (VarSeq::Seq1(43), Err(DriverError::Busy)));
    // finish without take does nothing.
    d.finish_driver_job(Ok(1), &mut o);
    assert!(o.0.is_empty());
    let job = d.take_driver_job().unwrap();
    assert_eq!(
        job,
        DriverJob {
            motor: 0,
            driver: DriverInfo {
                kind: DriverKind::Tmc2209,
                address: 2,
                configured: false,
            },
            reg: 0x06,
            write: None,
            socket: false,
        }
    );
    assert_eq!(job.op(), tmc_uart::Op::Read { reg: 0x06 });
    assert_eq!(d.take_driver_job(), None, "taken once");
    d.finish_driver_job(Ok(0x2100_0000), &mut o);
    let (seq, r) = o.one::<DriverRegResult>(DriverRegEp::RESP_ID);
    assert_eq!((seq, r), (VarSeq::Seq1(42), Ok(0x2100_0000)));
    // Slot free again; a write job and an error result.
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        44,
        &DriverReg {
            motor: 0,
            reg: 0x10,
            write: Some(0x1F10),
        },
    );
    let job = d.take_driver_job().unwrap();
    assert_eq!(
        job.op(),
        tmc_uart::Op::Write {
            reg: 0x10,
            value: 0x1F10
        }
    );
    d.finish_driver_job(Err(DriverError::NoReply), &mut o);
    let (_, r) = o.one::<DriverRegResult>(DriverRegEp::RESP_ID);
    assert_eq!(r, Err(DriverError::NoReply));
}

#[test]
fn driver_request_errors_reply_at_once() {
    let mut d = dev();
    for (motor, reg, want) in [
        (1u8, 0u8, DriverError::NoBus),
        (5, 0, DriverError::NoSuchMotor),
        (0, 0x80, DriverError::BadRegister),
    ] {
        let mut o = out();
        send(
            &mut d,
            &mut o,
            DriverRegEp::REQ_ID,
            1,
            &DriverReg {
                motor,
                reg,
                write: None,
            },
        );
        assert_eq!(o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1, Err(want));
    }
    assert_eq!(d.take_driver_job(), None);
}

#[test]
fn default_hal_has_no_bus_and_enable_is_a_no_op() {
    let mut d: Device<Plain, 1, 2, 0> = Device::new(Plain, cfg());
    let mut buf = [0u8; BUF];
    let mut o = out();
    let n = encode(&mut buf, DriverInfoEp::REQ_ID, 1, &0u8).unwrap();
    d.handle(&buf[..n], &mut o);
    assert_eq!(o.0.len(), 1);
    let n = encode(
        &mut buf,
        MotorEnableEp::REQ_ID,
        1,
        &MotorEnable {
            motor: 0,
            enable: true,
        },
    )
    .unwrap();
    d.handle(&buf[..n], &mut o);
    assert!(d.motor_enabled(0));
}

#[test]
fn configuration_gate() {
    let mut d = dev();
    // Motor 0 has a driver bus: gated until configured.
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::NotConfigured));
    assert_eq!(
        start(&mut d, 0, 1000),
        Err(EnqueueError::DriverUnconfigured)
    );
    let mut o = out();
    send(
        &mut d,
        &mut o,
        GroupJoinEp::REQ_ID,
        1,
        &GroupJoin {
            group: GroupRef { group: 1, seq: 1 },
            motors: 1,
            keepalive_ticks: 0,
        },
    );
    assert_eq!(
        o.one::<JoinResult>(GroupJoinEp::RESP_ID).1,
        Err(GroupError::NotConfigured)
    );
    // Motor 1 is plain STEP/DIR: not gated.
    assert!(enable(&mut d, 1, true).is_ok());
    // "Done" needs a successful write first; a failed write does not count.
    assert_eq!(
        set_configured(&mut d, 0, true),
        Err(DriverError::NotWritten)
    );
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        2,
        &DriverReg {
            motor: 0,
            reg: 0,
            write: Some(1),
        },
    );
    d.take_driver_job().unwrap();
    d.finish_driver_job(Err(DriverError::NoReply), &mut o);
    assert_eq!(
        set_configured(&mut d, 0, true),
        Err(DriverError::NotWritten)
    );
    assert_eq!(set_configured(&mut d, 1, true), Err(DriverError::NoBus));
    configure(&mut d);
    let mut o = out();
    send(&mut d, &mut o, DriverInfoEp::REQ_ID, 1, &0u8);
    assert!(
        o.one::<DriverInfoResult>(DriverInfoEp::RESP_ID)
            .1
            .unwrap()
            .configured
    );
    // Enabled at standstill: a retune write is accepted and keeps the
    // motor configured; "done" refused; reads allowed.
    enable(&mut d, 0, true).unwrap();
    assert_eq!(write_reg(&mut d, 0x10, 0), Ok(0));
    assert!(info(&mut d, 0).unwrap().configured, "retune keeps it");
    assert_eq!(
        set_configured(&mut d, 0, true),
        Err(DriverError::MotorActive)
    );
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        3,
        &DriverReg {
            motor: 0,
            reg: 6,
            write: None,
        },
    );
    assert!(d.take_driver_job().is_some(), "read accepted while enabled");
    d.finish_driver_job(Ok(0x2100_0000), &mut o);
    // Moving: writes refused, unconfigure refused too.
    assert!(start(&mut d, 0, 1000).is_ok());
    assert_eq!(write_reg(&mut d, 0x10, 0), Err(DriverError::MotorActive));
    assert_eq!(
        set_configured(&mut d, 0, false),
        Err(DriverError::MotorActive)
    );
    d.halt();
    // Unconfigure releases the driver and gates it again.
    assert_eq!(set_configured(&mut d, 0, false), Ok(()));
    assert!(!d.motor_enabled(0));
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::NotConfigured));
    // A write after "done" starts a new configuration.
    configure(&mut d);
    assert_eq!(write_reg(&mut d, 0x10, 0), Ok(0));
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::NotConfigured));
    assert_eq!(set_configured(&mut d, 0, true), Ok(()));
    assert!(enable(&mut d, 0, true).is_ok());
}

#[test]
fn enable_waits_for_a_write_in_progress_and_cancel_drops_the_reply() {
    let mut d = dev();
    configure(&mut d);
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        5,
        &DriverReg {
            motor: 0,
            reg: 0x10,
            write: Some(0),
        },
    );
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::DriverBusy));
    let job = d.take_driver_job().unwrap();
    // Session ends while the job runs: no reply afterwards, write not counted.
    d.cancel_driver_job();
    d.finish_driver_job(Ok(job.write.unwrap()), &mut o);
    assert!(o.0.is_empty());
    assert_eq!(
        set_configured(&mut d, 0, true),
        Err(DriverError::NotWritten)
    );
}

#[test]
fn an_unavailable_motor_keeps_its_index_and_refuses_every_motor_request() {
    // Motor 0 (the one with a driver bus) is the inert slot; motor 1
    // (plain STEP/DIR) keeps index 1 and works as before.
    let mut d = dev();
    d.hal_mut().unavailable = Some(0);
    assert_eq!(d.capabilities().motors, 2);
    assert_eq!(d.capabilities().unavailable_motors, 0b01);
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::Unavailable));
    assert_eq!(enable(&mut d, 0, false), Err(EnableError::Unavailable));
    assert_eq!(start(&mut d, 0, 1000), Err(EnqueueError::Unavailable));
    assert_eq!(write_reg(&mut d, 0, 1), Err(DriverError::Unavailable));
    assert_eq!(
        set_configured(&mut d, 0, true),
        Err(DriverError::Unavailable)
    );
    let mut o = out();
    send(&mut d, &mut o, DriverInfoEp::REQ_ID, 1, &0u8);
    assert_eq!(
        o.one::<DriverInfoResult>(DriverInfoEp::RESP_ID).1,
        Err(DriverError::Unavailable)
    );
    let mut o = out();
    send(
        &mut d,
        &mut o,
        Position::REQ_ID,
        1,
        &GetPosition { motor: 0 },
    );
    assert_eq!(
        o.one::<PositionResult>(Position::RESP_ID).1,
        Err(MotorError::Unavailable)
    );
    let join = |d: &mut Dev, motors: u8| {
        let mut o = out();
        let j = GroupJoin {
            group: GroupRef { group: 1, seq: 1 },
            motors,
            keepalive_ticks: 0,
        };
        send(d, &mut o, GroupJoinEp::REQ_ID, 1, &j);
        o.one::<JoinResult>(GroupJoinEp::RESP_ID).1
    };
    assert_eq!(join(&mut d, 0b11), Err(GroupError::Unavailable));
    assert!(
        d.hal().enables.is_empty(),
        "the inert slot's ENABLE never moved"
    );
    // Motor 1 is unaffected: enables and streams.
    assert!(enable(&mut d, 1, true).unwrap().enabled);
    assert!(start(&mut d, 1, 1000).is_ok());
    assert_eq!(d.hal().enables, [(1, true)]);
    assert!(d.motor_busy(1) && !d.motor_busy(0));
    // Out of range is still NoSuchMotor, not Unavailable.
    assert_eq!(enable(&mut d, 2, true), Err(EnableError::NoSuchMotor));
    assert_eq!(d.capabilities().unavailable_motors, 0b01);
    // (Motor 1 alone gets past the availability check: it is refused
    // only because its stream is running.)
    assert_eq!(join(&mut d, 0b10), Err(GroupError::MotorBusy));
}

fn attach(d: &mut Dev, motor: u8, address: u8) -> ConfiguredResult {
    attach_kind(d, motor, DriverKind::Tmc2209, address)
}

fn attach_kind(d: &mut Dev, motor: u8, kind: DriverKind, address: u8) -> ConfiguredResult {
    let mut o = out();
    send(
        d,
        &mut o,
        DriverAttachEp::REQ_ID,
        3,
        &DriverAttach {
            motor,
            kind,
            address,
        },
    );
    o.one::<ConfiguredResult>(DriverAttachEp::RESP_ID).1
}

fn info(d: &mut Dev, motor: u8) -> DriverInfoResult {
    let mut o = out();
    send(d, &mut o, DriverInfoEp::REQ_ID, 4, &motor);
    o.one::<DriverInfoResult>(DriverInfoEp::RESP_ID).1
}

/// Run one register job on `motor` (success), returning (reply, job).
fn reg_on(d: &mut Dev, motor: u8, write: Option<u32>) -> (DriverRegResult, Option<DriverJob>) {
    let mut o = out();
    send(
        d,
        &mut o,
        DriverRegEp::REQ_ID,
        5,
        &DriverReg {
            motor,
            reg: 0,
            write,
        },
    );
    let job = d.take_driver_job();
    if let Some(j) = job {
        d.finish_driver_job(Ok(j.write.unwrap_or(7)), &mut o);
    }
    (o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1, job)
}

#[test]
fn socket_attach_turns_the_gate_on() {
    let mut d = dev();
    // Unattached socket: no bus, ungated (VREF module or plain stepstick).
    assert_eq!(info(&mut d, 1), Err(DriverError::NoBus));
    assert_eq!(enable(&mut d, 1, true).map(|a| a.enabled), Ok(true));
    // Attach is refused while energised: the gate must never close on
    // an enabled motor.
    assert_eq!(attach(&mut d, 1, 0), Err(DriverError::MotorActive));
    assert_eq!(enable(&mut d, 1, false).map(|a| a.enabled), Ok(false));
    assert_eq!(attach(&mut d, 1, 4), Err(DriverError::BadAddress));
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    assert_eq!(
        info(&mut d, 1),
        Ok(DriverInfo {
            kind: DriverKind::Tmc2209,
            address: 0,
            configured: false
        })
    );
    // Attached but not configured: enable, stream and group refused.
    assert_eq!(enable(&mut d, 1, true), Err(EnableError::NotConfigured));
    assert_eq!(
        start(&mut d, 1, 1000),
        Err(EnqueueError::DriverUnconfigured)
    );
    assert_eq!(
        set_configured(&mut d, 1, true),
        Err(DriverError::NotWritten)
    );
    // A job on the socket line says so.
    let (r, job) = reg_on(&mut d, 1, Some(0x1C0));
    assert_eq!(r, Ok(0x1C0));
    let job = job.unwrap();
    assert!(job.socket);
    assert_eq!(job.driver.address, 0);
    assert_eq!(set_configured(&mut d, 1, true), Ok(()));
    assert_eq!(enable(&mut d, 1, true).map(|a| a.enabled), Ok(true));
    // Same attach again: a no-op, even enabled; another address is refused
    // while enabled.
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    assert_eq!(info(&mut d, 1).map(|i| i.configured), Ok(true));
    assert_eq!(attach(&mut d, 1, 1), Err(DriverError::MotorActive));
    assert_eq!(enable(&mut d, 1, false).map(|a| a.enabled), Ok(false));
    // Re-attach at another address restarts unconfigured.
    assert_eq!(attach(&mut d, 1, 1), Ok(()));
    assert_eq!(enable(&mut d, 1, true), Err(EnableError::NotConfigured));
    // Host loss leaves attach and gate in place.
    d.host_link_lost();
    assert_eq!(info(&mut d, 1).map(|i| i.address), Ok(1));
}

#[test]
fn socket_attach_refusals() {
    let mut d = dev();
    // Board driver: refused, and its info is unchanged.
    assert_eq!(attach(&mut d, 0, 0), Err(DriverError::BoardDriver));
    assert_eq!(info(&mut d, 0).map(|i| i.address), Ok(2));
    assert_eq!(attach(&mut d, 2, 0), Err(DriverError::NoSuchMotor));
    let mut d = Device::new(
        Mock {
            no_line: true,
            ..Mock::default()
        },
        cfg(),
    );
    assert_eq!(attach(&mut d, 1, 0), Err(DriverError::NoBus));
    let mut d = Device::new(
        Mock {
            unavailable: Some(1),
            ..Mock::default()
        },
        cfg(),
    );
    assert_eq!(attach(&mut d, 1, 0), Err(DriverError::Unavailable));
    assert!(d.hal().enables.is_empty());
}

/// An SPI module (TMC5160) in a socket: its line is the chip select, so
/// the socket needs the board's SPI bus; address 0 only; gated like any
/// attached module; its jobs carry the kind so the board code picks the
/// SPI path; a TMC2209 attach on the same socket replaces it.
#[test]
fn spi_module_attach() {
    let mut d = dev();
    assert_eq!(
        attach_kind(&mut d, 1, DriverKind::Tmc5160, 1),
        Err(DriverError::BadAddress)
    );
    assert_eq!(attach_kind(&mut d, 1, DriverKind::Tmc5160, 0), Ok(()));
    assert_eq!(
        info(&mut d, 1),
        Ok(DriverInfo {
            kind: DriverKind::Tmc5160,
            address: 0,
            configured: false
        })
    );
    assert_eq!(enable(&mut d, 1, true), Err(EnableError::NotConfigured));
    let (r, job) = reg_on(&mut d, 1, Some(0x0A));
    assert_eq!(r, Ok(0x0A));
    let job = job.unwrap();
    assert!(job.socket && job.driver.kind.spi());
    assert_eq!(
        job.spi_op(),
        tmc_spi::Op::Write {
            reg: 0,
            value: 0x0A
        }
    );
    assert_eq!(set_configured(&mut d, 1, true), Ok(()));
    assert_eq!(enable(&mut d, 1, true).map(|a| a.enabled), Ok(true));
    // Another kind on an enabled motor: refused; released: restarts
    // unconfigured.
    assert_eq!(attach(&mut d, 1, 0), Err(DriverError::MotorActive));
    assert_eq!(enable(&mut d, 1, false).map(|a| a.enabled), Ok(false));
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    assert_eq!(info(&mut d, 1).map(|i| i.kind), Ok(DriverKind::Tmc2209));
    assert_eq!(enable(&mut d, 1, true), Err(EnableError::NotConfigured));
    // A socket line without an SPI bus takes UART modules only.
    let mut d = Device::new(
        Mock {
            no_spi: true,
            ..Mock::default()
        },
        cfg(),
    );
    assert_eq!(
        attach_kind(&mut d, 1, DriverKind::Tmc5160, 0),
        Err(DriverError::NoBus)
    );
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
}

/// TMC5160 retune set: current and chopper registers on an enabled idle
/// motor; GLOBALSCALER, protection, gate drive, OTP and the motion
/// controller refused.
#[test]
fn tmc5160_retune_registers() {
    let mut d = dev();
    assert_eq!(attach_kind(&mut d, 1, DriverKind::Tmc5160, 0), Ok(()));
    let (r, _) = reg_on(&mut d, 1, Some(1));
    assert_eq!(r, Ok(1));
    assert_eq!(set_configured(&mut d, 1, true), Ok(()));
    assert_eq!(enable(&mut d, 1, true).map(|a| a.enabled), Ok(true));
    for reg in 0u8..=0x7F {
        let mut o = out();
        send(
            &mut d,
            &mut o,
            DriverRegEp::REQ_ID,
            6,
            &DriverReg {
                motor: 1,
                reg,
                write: Some(0),
            },
        );
        let allowed = [0x00, 0x01, 0x10, 0x11, 0x13, 0x14, 0x15, 0x6C, 0x6D, 0x70].contains(&reg);
        if let Some(j) = d.take_driver_job() {
            assert!(allowed, "reg {reg:#x} accepted");
            d.finish_driver_job(Ok(0), &mut o);
            assert_eq!(o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1, Ok(0));
            assert_eq!(j.reg, reg);
        } else {
            assert!(!allowed, "reg {reg:#x} refused");
            assert_eq!(
                o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1,
                Err(DriverError::MotorActive)
            );
        }
    }
    // Still configured and enabled after the retunes.
    assert_eq!(info(&mut d, 1).map(|i| i.configured), Ok(true));
}

/// Socket jobs follow the board-bus rules alone (ksk-exc3: the line is
/// timed by DMA, nothing is masked): reads while every motor moves,
/// writes refused only while their own motor moves (on an enabled idle
/// motor: the retune registers, ksk-k5sd).
#[test]
fn socket_reads_run_during_motion_and_writes_follow_the_board_bus_rule() {
    let mut d = dev();
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    // Configure the socket motor (one write, then the flag) and motor 0.
    assert_eq!(reg_on(&mut d, 1, Some(0x1C0)).0, Ok(0x1C0));
    assert_eq!(set_configured(&mut d, 1, true), Ok(()));
    configure(&mut d);
    // Motor 0 (board bus) streaming: a write to the idle socket motor and
    // a read of it are accepted.
    assert_eq!(enable(&mut d, 0, true).map(|a| a.enabled), Ok(true));
    assert!(start(&mut d, 0, 100_000).is_ok());
    assert!(!d.motion_idle());
    let (r, job) = reg_on(&mut d, 1, None);
    assert_eq!(r, Ok(7));
    assert!(job.is_some_and(|j| j.socket && j.write.is_none()));
    let (r, job) = reg_on(&mut d, 1, Some(0x10));
    assert_eq!(r, Ok(0x10));
    assert!(job.is_some_and(|j| j.socket));
    // The write cleared the configured flag (as on the board bus).
    assert_eq!(set_configured(&mut d, 1, true), Ok(()));
    // The socket motor enabled at standstill: a retune write (GCONF) goes
    // through and keeps it configured, as on the board bus.
    assert_eq!(enable(&mut d, 1, true).map(|a| a.enabled), Ok(true));
    let (r, job) = reg_on(&mut d, 1, Some(0x1C4));
    assert_eq!(r, Ok(0x1C4));
    assert!(job.is_some_and(|j| j.socket));
    assert_eq!(info(&mut d, 1).map(|i| i.configured), Ok(true));
    // Enabled and moving: reads yes, writes no.
    assert!(start(&mut d, 1, 100_000).is_ok());
    assert_eq!(reg_on(&mut d, 1, None).0, Ok(7));
    let (r, job) = reg_on(&mut d, 1, Some(0x10));
    assert_eq!(r, Err(DriverError::MotorActive));
    assert!(job.is_none());
    // The same refusal on the board bus.
    assert_eq!(write_reg(&mut d, 0x10, 1), Err(DriverError::MotorActive));
}

/// A socket read request on motor 1: the immediate reply, if refused.
fn socket_read(d: &mut Dev, o: &mut Out) {
    send(
        d,
        o,
        DriverRegEp::REQ_ID,
        5,
        &DriverReg {
            motor: 1,
            reg: 6,
            write: None,
        },
    );
}

const SG: GroupRef = GroupRef { group: 3, seq: 1 };

fn socket_dev() -> Dev {
    let mut d = dev();
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    configure(&mut d);
    d.configure_input(InputConfig {
        input: 0,
        pull: Some(InputPull::Up),
    })
    .unwrap();
    d
}

fn arm_input(d: &mut Dev) -> ArmResult {
    d.trigger_arm(TriggerArm {
        group: SG,
        condition: TriggerCondition::Digital {
            input: 0,
            level: true,
            min_ticks: 0,
        },
        alive_ticks: 0,
    })
}

/// Tick-timed activity (a stop group, a trigger, a keepalive, a pin
/// toggle: what homing, probing and STALLGUARD_TUNE run) no longer holds a
/// socket job back.
#[test]
fn socket_jobs_run_alongside_tick_timed_work() {
    type Setup = fn(&mut Dev);
    let cases: [(&str, Setup); 4] = [
        ("group joined", |d| {
            d.group_join(GroupJoin {
                group: SG,
                motors: 0b01,
                keepalive_ticks: 0,
            })
            .unwrap();
        }),
        ("trigger armed, no local member", |d| {
            arm_input(d).unwrap();
        }),
        ("keepalive running", |d| {
            d.group_join(GroupJoin {
                group: SG,
                motors: 0b01,
                keepalive_ticks: 50_000,
            })
            .unwrap();
            arm_input(d).unwrap();
        }),
        ("pin toggle scheduled", |d| {
            d.schedule_toggle(ScheduleToggle {
                pin: 0,
                tick: 10_000,
            })
            .unwrap();
        }),
    ];
    for (what, setup) in cases {
        let mut d = socket_dev();
        setup(&mut d);
        let (r, job) = reg_on(&mut d, 1, None);
        assert_eq!(r, Ok(7), "{what}");
        assert!(job.is_some_and(|j| j.socket), "{what}");
    }
}

/// While a socket job is taken, stream starts, joins, arms and pin
/// toggles are accepted (no `SocketBusy` any more), and the job still
/// completes with its reply.
#[test]
fn a_taken_socket_job_refuses_nothing() {
    let mut d = socket_dev();
    assert!(enable(&mut d, 0, true).unwrap().enabled);
    let mut o = out();
    socket_read(&mut d, &mut o);
    assert!(o.0.is_empty(), "accepted, no reply yet");
    let job = d.take_driver_job().unwrap();
    assert!(job.socket);
    assert_eq!(
        d.group_join(GroupJoin {
            group: SG,
            motors: 0b01,
            keepalive_ticks: 0,
        }),
        Ok(())
    );
    assert!(arm_input(&mut d).is_ok());
    assert!(
        d.schedule_toggle(ScheduleToggle {
            pin: 0,
            tick: 10_000
        })
        .is_ok()
    );
    assert!(start(&mut d, 0, 100_000).is_ok());
    d.finish_driver_job(Ok(5), &mut o);
    assert_eq!(o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1, Ok(5));
}

/// ksk-1kvk: the host session ends (USB bus reset, port closed) while a
/// socket-line job is taken and the motors are enabled. The board code's
/// session end (`cancel_driver_job`, `cancel_eddy_probe_job`,
/// `host_link_lost`) must leave the link answering the next session: its
/// identify is answered, a new driver request is accepted (not `Busy`),
/// the old job's late finish sends nothing and does not take the new
/// job's place, and the new job's reply carries the new request's seq.
#[test]
fn a_session_end_during_a_socket_job_leaves_the_link_answering() {
    let mut d = socket_dev();
    assert!(enable(&mut d, 0, true).unwrap().enabled);
    let mut o = out();
    socket_read(&mut d, &mut o);
    let old = d.take_driver_job().unwrap();
    assert!(old.socket);
    // The session ends while the line transaction runs.
    d.cancel_driver_job();
    d.cancel_eddy_probe_job();
    d.host_link_lost();
    d.tick(&mut o);
    let _ = o.0.drain(..).count();
    // The next session: identify answered.
    send(&mut d, &mut o, Identify::REQ_ID, 1, &());
    let (seq, _) = o.one::<kiseki_proto::Identity>(Identify::RESP_ID);
    assert_eq!(seq, VarSeq::Seq1(1));
    // A new register read on the same line is accepted.
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        2,
        &DriverReg {
            motor: 1,
            reg: 6,
            write: None,
        },
    );
    assert!(o.0.is_empty(), "accepted, not refused Busy");
    // The old transaction ends now: no reply, the new job stays.
    d.finish_driver_job(Ok(0xDEAD), &mut o);
    assert!(o.0.is_empty(), "nothing of the old session");
    let new = d.take_driver_job().expect("the new job is still pending");
    assert!(new.socket && new.write.is_none());
    d.finish_driver_job(Ok(7), &mut o);
    let (seq, r) = o.one::<DriverRegResult>(DriverRegEp::RESP_ID);
    assert_eq!(r, Ok(7));
    assert_eq!(seq, VarSeq::Seq1(2));
}

/// A session ends while the bus task writes a retune register of an
/// enabled motor: the job stays pending (orphaned) until the bus task
/// finishes it, so no stream start or enable gets in under the write, and
/// the finished write (unverified) leaves the motor unconfigured.
#[test]
fn an_orphaned_write_stays_pending_until_the_bus_task_finishes() {
    let mut d = dev();
    configure(&mut d);
    enable(&mut d, 0, true).unwrap();
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        6,
        &DriverReg {
            motor: 0,
            reg: 0x6C,
            write: Some(5),
        },
    );
    let job = d.take_driver_job().unwrap();
    d.cancel_driver_job();
    assert_eq!(
        start(&mut d, 0, 1000),
        Err(EnqueueError::DriverUnconfigured),
        "no start under the orphaned write"
    );
    assert_eq!(enable(&mut d, 0, false).map(|a| a.enabled), Ok(false));
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::DriverBusy));
    assert_eq!(write_reg(&mut d, 0x10, 1), Err(DriverError::Busy));
    assert_eq!(d.take_driver_job(), None);
    d.finish_driver_job(Ok(job.write.unwrap()), &mut o);
    assert!(o.0.is_empty(), "no reply to the old session");
    assert!(!info(&mut d, 0).unwrap().configured);
    assert_eq!(
        set_configured(&mut d, 0, true),
        Err(DriverError::NotWritten)
    );
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::NotConfigured));
    // Still enabled when it finishes: unconfigured too, so no start.
    configure(&mut d);
    enable(&mut d, 0, true).unwrap();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        7,
        &DriverReg {
            motor: 0,
            reg: 0x10,
            write: Some(5),
        },
    );
    let job = d.take_driver_job().unwrap();
    d.cancel_driver_job();
    d.finish_driver_job(Ok(job.write.unwrap()), &mut o);
    assert!(o.0.is_empty());
    assert!(!info(&mut d, 0).unwrap().configured);
    assert_eq!(
        start(&mut d, 0, 1000),
        Err(EnqueueError::DriverUnconfigured)
    );
    // A job not yet taken is simply dropped.
    assert_eq!(set_configured(&mut d, 0, false), Ok(()));
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        8,
        &DriverReg {
            motor: 0,
            reg: 0x10,
            write: Some(5),
        },
    );
    d.cancel_driver_job();
    assert_eq!(d.take_driver_job(), None);
    assert_eq!(write_reg(&mut d, 0x10, 2), Ok(2));
}

/// A session ends while the bus task reads a register of a configured,
/// enabled motor: the read is dropped at once (not orphaned), so stream
/// starts and the next session's requests go through, the motor stays
/// configured, and the read's late finish sends nothing, changes nothing
/// and leaves the next job in place.
#[test]
fn a_session_end_during_a_taken_read_blocks_nothing() {
    let mut d = dev();
    configure(&mut d);
    enable(&mut d, 0, true).unwrap();
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        6,
        &DriverReg {
            motor: 0,
            reg: 0x6F,
            write: None,
        },
    );
    let old = d.take_driver_job().unwrap();
    assert!(old.write.is_none());
    d.cancel_driver_job();
    assert!(info(&mut d, 0).unwrap().configured);
    assert!(
        enable(&mut d, 0, true).unwrap().enabled,
        "enable not DriverBusy"
    );
    assert!(start(&mut d, 0, 1000).is_ok(), "a start is not refused");
    // The next session's request is accepted, not Busy (a read: the motor
    // now has a stream).
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        7,
        &DriverReg {
            motor: 0,
            reg: 0x6F,
            write: None,
        },
    );
    assert!(o.0.is_empty(), "accepted, no reply yet");
    // The old read ends now: no reply, the motor still configured, the new
    // read still pending and answered with its own seq.
    d.finish_driver_job(Ok(0xDEAD), &mut o);
    assert!(o.0.is_empty(), "nothing of the old session");
    assert!(info(&mut d, 0).unwrap().configured);
    let new = d.take_driver_job().expect("the new job is still pending");
    assert_eq!((new.motor, new.write), (0, None));
    d.finish_driver_job(Ok(3), &mut o);
    let (seq, r) = o.one::<DriverRegResult>(DriverRegEp::RESP_ID);
    assert_eq!(r, Ok(3));
    assert_eq!(seq, VarSeq::Seq1(7));
    assert!(info(&mut d, 0).unwrap().configured);
}

/// ksk-k5sd (user decision 2026-12-06): on an enabled motor at standstill
/// only the retune registers may be written; a write released in between
/// starts a new configuration; no stream starts under a pending write.
#[test]
fn enabled_idle_writes_are_retunes_of_the_allowed_registers() {
    let mut d = dev();
    configure(&mut d);
    enable(&mut d, 0, true).unwrap();
    // The retune set: GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN, TPWMTHRS,
    // TCOOLTHRS, SGTHRS, COOLCONF, CHOPCONF, PWMCONF.
    for reg in [0x00, 0x01, 0x10, 0x11, 0x13, 0x14, 0x40, 0x42, 0x6C, 0x70] {
        assert_eq!(write_reg(&mut d, reg, 1), Ok(1), "reg {reg:#x}");
    }
    // Outside it: SLAVECONF, OTP_PROG, FACTORY_CONF, VACTUAL (turns the
    // motor by itself), read-only registers.
    for reg in [0x02, 0x03, 0x04, 0x07, 0x22, 0x6A, 0x6F] {
        assert_eq!(
            write_reg(&mut d, reg, 1),
            Err(DriverError::MotorActive),
            "reg {reg:#x}"
        );
    }
    assert!(info(&mut d, 0).unwrap().configured);
    assert!(d.motor_enabled(0), "never released");
    // Released: every register again, and a write is a new configuration.
    enable(&mut d, 0, false).unwrap();
    assert_eq!(write_reg(&mut d, 0x22, 0), Ok(0));
    assert!(!info(&mut d, 0).unwrap().configured);
    assert_eq!(set_configured(&mut d, 0, true), Ok(()));
    enable(&mut d, 0, true).unwrap();
    // A retune pending: no stream start under it; enable is a no-op.
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        6,
        &DriverReg {
            motor: 0,
            reg: 0x10,
            write: Some(5),
        },
    );
    assert_eq!(
        start(&mut d, 0, 1000),
        Err(EnqueueError::DriverUnconfigured)
    );
    let job = d.take_driver_job().unwrap();
    // Released while the write runs (host or fault): the write counts as
    // a new configuration, the motor is unconfigured.
    assert_eq!(enable(&mut d, 0, false).map(|a| a.enabled), Ok(false));
    d.finish_driver_job(Ok(job.write.unwrap()), &mut o);
    assert!(!info(&mut d, 0).unwrap().configured);
    assert_eq!(enable(&mut d, 0, true), Err(EnableError::NotConfigured));
    assert_eq!(set_configured(&mut d, 0, true), Ok(()));
    // A finished retune lets the stream start.
    enable(&mut d, 0, true).unwrap();
    assert_eq!(write_reg(&mut d, 0x10, 6), Ok(6));
    assert!(start(&mut d, 0, 1000).is_ok());
}
