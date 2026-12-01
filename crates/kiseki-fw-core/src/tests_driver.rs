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
}
impl DeviceIdentity for Mock {}
impl crate::EddyProbes for Mock {}
impl crate::Leds for Mock {}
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
            .filter(|m| key_matches(&split(m).unwrap().0.key, key))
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
    // Enabled: writes and "done" refused, reads allowed.
    enable(&mut d, 0, true).unwrap();
    assert_eq!(write_reg(&mut d, 0x10, 0), Err(DriverError::MotorActive));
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
    // Moving: unconfigure refused too.
    assert!(start(&mut d, 0, 1000).is_ok());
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
    let mut o = out();
    send(
        d,
        &mut o,
        DriverAttachEp::REQ_ID,
        3,
        &DriverAttach {
            motor,
            kind: DriverKind::Tmc2209,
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

#[test]
fn socket_jobs_wait_for_every_motor_to_stand_still() {
    let mut d = dev();
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    // Motor 0 (board bus) configured and streaming.
    configure(&mut d);
    assert_eq!(enable(&mut d, 0, true).map(|a| a.enabled), Ok(true));
    assert!(start(&mut d, 0, 100_000).is_ok());
    assert!(!d.motion_idle());
    let (r, job) = reg_on(&mut d, 1, None);
    assert_eq!(r, Err(DriverError::MotorActive));
    assert!(job.is_none());
    // The board bus is not restricted (reads during motion).
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        5,
        &DriverReg {
            motor: 0,
            reg: 6,
            write: None,
        },
    );
    assert!(d.take_driver_job().is_some_and(|j| !j.socket));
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

fn quiet_socket_dev() -> Dev {
    let mut d = dev();
    assert_eq!(attach(&mut d, 1, 0), Ok(()));
    configure(&mut d);
    d.configure_input(InputConfig {
        input: 0,
        pull: Some(InputPull::Up),
    })
    .unwrap();
    assert!(d.socket_quiet());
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

/// Every tick-timed activity makes a socket job refused (`Busy`) at
/// request time; after disarm it is accepted.
#[test]
fn socket_jobs_need_a_quiet_device() {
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
        let mut d = quiet_socket_dev();
        setup(&mut d);
        assert!(!d.socket_quiet(), "{what}");
        let (r, job) = reg_on(&mut d, 1, None);
        assert_eq!(r, Err(DriverError::Busy), "{what}");
        assert!(job.is_none(), "{what}");
        // The board bus is not restricted.
        assert_eq!(write_reg(&mut d, 0x10, 1), Ok(1), "{what}");
        if what == "pin toggle scheduled" {
            d.halt();
        } else {
            d.group_disarm(SG);
        }
        assert!(d.socket_quiet(), "{what}");
        assert_eq!(reg_on(&mut d, 1, None).0, Ok(7), "{what}");
    }
}

/// While a socket job is taken, stream starts, joins, arms and pin toggles
/// are refused with `SocketBusy`; after its reply they are accepted.
#[test]
fn a_taken_socket_job_refuses_tick_timed_work() {
    let mut d = quiet_socket_dev();
    assert!(enable(&mut d, 0, true).unwrap().enabled);
    let mut o = out();
    socket_read(&mut d, &mut o);
    let job = d.take_socket_job(&mut o).unwrap();
    assert!(job.socket);
    assert_eq!(start(&mut d, 0, 100_000), Err(EnqueueError::SocketBusy));
    let j = GroupJoin {
        group: SG,
        motors: 0b01,
        keepalive_ticks: 0,
    };
    assert_eq!(d.group_join(j), Err(GroupError::SocketBusy));
    assert_eq!(arm_input(&mut d), Err(GroupError::SocketBusy));
    assert_eq!(
        d.schedule_toggle(ScheduleToggle {
            pin: 0,
            tick: 10_000
        }),
        Err(PinError::SocketBusy)
    );
    assert!(d.socket_quiet(), "nothing was accepted");
    d.finish_driver_job(Ok(5), &mut o);
    assert_eq!(o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1, Ok(5));
    assert!(start(&mut d, 0, 100_000).is_ok());
}

/// Accepted while quiet, but a join is handled before the take: the take
/// refuses the job (`Busy`) instead of running it.
#[test]
fn a_socket_job_is_rechecked_at_take() {
    let mut d = quiet_socket_dev();
    let mut o = out();
    socket_read(&mut d, &mut o);
    assert!(o.0.is_empty(), "accepted, no reply yet");
    d.group_join(GroupJoin {
        group: SG,
        motors: 0b01,
        keepalive_ticks: 0,
    })
    .unwrap();
    assert!(d.take_socket_job(&mut o).is_none());
    assert_eq!(
        o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1,
        Err(DriverError::Busy)
    );
    // A stream instead: `MotorActive`, as at request time.
    d.group_disarm(SG);
    assert!(enable(&mut d, 0, true).unwrap().enabled);
    socket_read(&mut d, &mut o);
    assert!(start(&mut d, 0, 100_000).is_ok());
    assert!(d.take_socket_job(&mut o).is_none());
    assert_eq!(
        o.one::<DriverRegResult>(DriverRegEp::RESP_ID).1,
        Err(DriverError::MotorActive)
    );
    // Board-bus jobs pass through unchanged.
    d.halt();
    let mut o = out();
    send(
        &mut d,
        &mut o,
        DriverRegEp::REQ_ID,
        6,
        &DriverReg {
            motor: 0,
            reg: 6,
            write: None,
        },
    );
    assert!(d.take_socket_job(&mut o).is_some_and(|j| !j.socket));
}
