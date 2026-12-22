// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-device`: talk to one Kiseki device (the device-level debug tool);
//! `ks-device --help` lists the commands and options (`cli.rs`).
//!
//! One transport is required for the commands that talk to a device:
//! `--serial PATH` opens a USB CDC-ACM device (e.g. `/dev/ttyACM0`) or the
//! pty printed by `ks-sim --pty`; `--can IFNAME [--id ID]` brings the bus
//! up as a host does (guard, reset node ids, discovery; `--force-can-reset`
//! overrides the guard) and talks to the device with that id, or to the only
//! device on the bus (it needs Linux SocketCAN and a running `ks-sim --can
//! IFNAME`, or a real device); `--sim` starts a simulated device in the
//! process, in virtual time (K-715), a bench device for `tick-bench`.
//! Nothing is simulated without `--sim`. Every CAN-using command does the
//! same bring-up (`home --sensor-can IF [--sensor-id ID]`, `sync-toggle
//! --a-can IF [--a-id ID]`). `--can-fixed-ids` (debug, simulator only) skips
//! discovery and uses the fixed node-0 pair 0x100/0x101, e.g. against
//! `ks-sim --can IF --tx-id 0x101 --rx-id 0x100`; real firmware never
//! answers there.
//!
//! `devices`, `board`, `home`, `home-sim` and `sync-toggle` take their own
//! options and no `--serial` or `--sim`.
#![forbid(unsafe_code)]
// Output goes through `kiseki_term::stdout()` / `stderr()` or the
// `kiseki_term::outln!` family, never `println!`: it would not strip the
// styles off a pipe, and it panics on a closed pipe (K-131).
#![warn(clippy::print_stdout, clippy::print_stderr)]

mod bench;
mod can_open;
mod cli;
mod devices_cmd;
mod halt_test;

use cli::{Cmd, DriverCmd};
use kiseki_host::Client;
use kiseki_host::clock::ClockModel;
use kiseki_host::motion::{Streamer, segment_from_poly};
use kiseki_link::BlockingLink;
use kiseki_proto::*;
use std::io::Write;
use std::time::Duration;

type Res = Result<(), Box<dyn std::error::Error>>;

/// `bootloader` on an image of any schema (K-924): the stable identify,
/// on CAN the frozen chip id, then the frozen bootloader request. The
/// lines to print, notices first, and what the chip id told.
fn bootloader<L: BlockingLink>(
    c: &mut Client<L>,
    port: Option<&str>,
) -> Result<(Vec<String>, Chip), Box<dyn std::error::Error>>
where
    L::Error: std::fmt::Debug,
{
    let mut out = Vec::new();
    let id = c.identify_stable()?;
    if id.schema_hash != SCHEMA_HASH {
        out.push(
            kiseki_term::notice(format!(
                "`{}` runs an image on another schema ({:#018x}, this host {SCHEMA_HASH:#018x}): sending the bootloader request, which every schema shares; \
                 its state is not read, and the reset releases its drivers (an unbraked Z drops): support the axes",
                id.device_id, id.schema_hash
            ))
            .to_string(),
        );
    }
    // The link the image was built for, from its build hash's must-match
    // word (no Describe on another schema).
    let link = kiseki_board::build_word::Word::decode(id.build_hash).map(|w| w.link);
    // Read before the request: the board leaves the link with it.
    let chip = if link == Some(kiseki_board::build_word::LinkCode::Can) {
        match c.chip_id_stable() {
            Ok(ch) if ch.uid_hash != 0 => Chip::Uuid(identity::katapult_can_uuid(ch.uid_hash)),
            Ok(_) => Chip::NoUid,
            Err(kiseki_host::HostError::Wire(_)) => Chip::NoMessage,
            Err(e) => Chip::Unread(e.to_string()),
        }
    } else {
        Chip::NoUid
    };
    let r = c.request::<BootloaderEnterEp>(&BootloaderEnter {
        magic: BOOTLOADER_MAGIC,
    });
    let kind = match r {
        Ok(Ok(ack)) => {
            out.push(format!(
                "device accepted: resetting into {:?} in {} ms; it leaves the link now",
                ack.kind, ack.reboot_after_ms
            ));
            Some(ack.kind)
        }
        Ok(Err(BootloaderError::NotSupported)) => {
            return Err(
                "refused: this image's bootloader cannot be entered from the application \
                 (sd-card: flash from the SD card at power on; an RP2040 on CAN: hold BOOT while plugging the \
                 board into USB, then copy the .uf2 file to the drive; see docs/user/05-flashing.md)"
                    .into(),
            );
        }
        Ok(Err(BootloaderError::MotorsMoving)) => {
            return Err("refused: a motor stream is running or queued; `halt` first".into());
        }
        Ok(Err(BootloaderError::BadMagic)) => {
            return Err("refused: bad magic (host and firmware disagree on the protocol)".into());
        }
        Err(e @ kiseki_host::HostError::Wire(_)) => {
            return Err(format!(
                "the image does not know the bootloader request ({e}): it is older than the request (2026-12-03)"
            )
            .into());
        }
        Err(e) => {
            // The board resets right after its reply, so the reply can be
            // lost; not an error by itself.
            out.push(
                kiseki_term::notice(format!(
                    "no reply to the bootloader request ({e}); it may be resetting"
                ))
                .to_string(),
            );
            None
        }
    };
    out.extend(next_hints(kind, link, &chip, port));
    Ok((out, chip))
}

/// What the chip id told before a bootloader request on CAN.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Chip {
    /// The chip's Katapult CAN UUID (from `kiseki/chip-id`).
    Uuid([u8; 6]),
    /// Not on CAN, or the chip has no unique id.
    NoUid,
    /// The image is older than `kiseki/chip-id`.
    NoMessage,
    /// The chip id could not be read.
    Unread(String),
}

/// The "next:" lines after a bootloader request: `kind` the bootloader the
/// board said it resets into (`None`: no reply), `link` the link its image
/// was built for.
fn next_hints(
    kind: Option<BootloaderKind>,
    link: Option<kiseki_board::build_word::LinkCode>,
    chip: &Chip,
    port: Option<&str>,
) -> Vec<String> {
    use kiseki_board::build_word::LinkCode;
    let on_can = link == Some(LinkCode::Can);
    match kind {
        Some(BootloaderKind::Katapult) | None if on_can => {
            // Katapult speaks its own CAN protocol and addresses nodes by
            // its own UUID (docs/katapult-interface.md); its CAN bit rate is
            // fixed when Katapult is built and must equal the bus rate.
            let uuid = match chip {
                Chip::Uuid(u) => u.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                _ => "<UUID>".into(),
            };
            let mut v = vec![format!(
                "next: wait ~1 s, then\n  cargo fw flash --config <printer config> --device <name> --katapult-uuid {uuid} --yes"
            )];
            match chip {
                Chip::Uuid(_) => v.push(format!("  (Katapult CAN UUID {uuid}, from the chip id)")),
                Chip::NoMessage => v.push(
                    "  the image has no chip-id message, so its UUID is not known here: the Katapult query lists the \
                     nodes waiting on the interface (`python3 flashtool.py -i <IFNAME> -q`, Katapult's tool); \
                     the board is the one that was not there before"
                        .into(),
                ),
                Chip::NoUid => v.push(
                    "  the chip reports no unique id: the Katapult query lists the waiting nodes \
                     (`python3 flashtool.py -i <IFNAME> -q`)"
                        .into(),
                ),
                Chip::Unread(e) => v.push(format!(
                    "  the chip id could not be read ({e}): the Katapult query lists the waiting nodes \
                     (`python3 flashtool.py -i <IFNAME> -q`)"
                )),
            }
            v
        }
        // A UART board enters Katapult on the same port, at the rate its
        // Katapult was built for, which `ks-fw flash` takes from the board
        // file.
        Some(BootloaderKind::Katapult) | None if link == Some(LinkCode::Uart) => vec![
            format!(
                "next: Katapult answers on the same port at the rate it was built for (the board file's \
                 `bootloader \"katapult\" baud=`, else the link's `baud=`; ks-fw flash opens the port at it); \
                 stop whatever else holds the port, then\n  \
                 ks-fw flash --config <printer config> --device <name> --port {} --yes",
                port.unwrap_or("<PORT>")
            ),
        ],
        Some(BootloaderKind::RomUsb) => vec![
            // RP2040 ROM: BOOTSEL mode, a USB drive taking UF2.
            "next: wait ~2 s for the RPI-RP2 USB drive (BOOTSEL mode, USB 2e8a:0003), then\n  \
             cargo fw flash --config <printer config> --device <name>   # writes the UF2 over PICOBOOT\n  \
             (or: cargo fw build --test-config fw/test-configs/eddy-usb.kdl, then copy the .uf2 it names to /media/$USER/RPI-RP2/)"
                .into(),
        ],
        Some(BootloaderKind::Katapult) => vec![
            "next: wait ~2 s, find Katapult (USB 1d50:6177) in /dev/serial/by-id/, then\n  \
             cargo fw flash --config <printer config> --device <name> --port /dev/serial/by-id/usb-katapult_<...>-if00 --yes"
                .into(),
        ],
        // The reply was lost: the board may be resetting all the same.
        None if link == Some(LinkCode::Usb) => vec![
            "next: if it reset into Katapult: wait ~2 s, find Katapult (USB 1d50:6177) in /dev/serial/by-id/, then\n  \
             cargo fw flash --config <printer config> --device <name> --port /dev/serial/by-id/usb-katapult_<...>-if00 --yes"
                .into(),
        ],
        _ => Vec::new(),
    }
}

/// How long a UART device's port stays silent after the open: `--uart-quiet`,
/// else the default host-loss timeout plus 2 s (the daemon's
/// `uart_quiet_period` without a config: the device may still run a previous
/// session with a longer timeout, which only a config or the user knows).
/// `None`: not a UART (no `--baud`) or 0.
fn uart_quiet(baud: Option<u32>, quiet: Option<f64>) -> Option<Duration> {
    baud?;
    let d = match quiet {
        Some(q) => Duration::from_secs_f64(q),
        None => Duration::from_millis(u64::from(HOST_TIMEOUT_DEFAULT_MS)) + Duration::from_secs(2),
    };
    (!d.is_zero()).then_some(d)
}

/// `port`: the serial path the device was opened by, for hints.
fn run<L: BlockingLink>(c: &mut Client<L>, cmd: &Cmd, schema_dir: &str, port: Option<&str>) -> Res
where
    L::Error: std::fmt::Debug,
{
    if matches!(cmd, Cmd::Bootloader) {
        // On any schema: the stable identify and the frozen request (K-924).
        for l in bootloader(c, port)?.0 {
            kiseki_term::outln!("{l}");
        }
        return Ok(());
    }
    let info = c.identify()?;
    let caps = info.caps;
    match cmd {
        Cmd::Identify => {
            if let Some(id) = c.identity() {
                kiseki_term::outln!("{}", devices_cmd::describe(id));
            }
            kiseki_term::outln!("{info:#?}");
            kiseki_term::outln!(
                "schema hash {:016x}, board hash {:016x}, link {:?}, max message {} (client uses {})",
                info.schema_hash,
                info.board_hash,
                info.link,
                caps.max_message,
                c.max_message()
            );
            if info.uid_hash != 0 {
                // The chip's Katapult CAN UUID (user decision 2026-12-02):
                // what `cargo fw flash ... --katapult-uuid` takes.
                let u = kiseki_proto::identity::katapult_can_uuid(info.uid_hash);
                let hex = u.iter().map(|b| format!("{b:02x}")).collect::<String>();
                // Its first 4 hex digits: the chip suffix of an image built
                // with `id-suffix="chip"` (ksk-mxnz).
                // A chip id of all 0x00 or 0xFF bytes gives none: `-none`.
                let suffix = kiseki_proto::identity::chip_suffix(info.uid_hash)
                    .map_or("none (the chip id is all 0x00 or 0xFF)".into(), |s| {
                        String::from_utf8_lossy(&s).into_owned()
                    });
                kiseki_term::outln!("Katapult CAN UUID {hex} (chip suffix {suffix})");
            }
            match c.request::<SystemInfoEp>(&()) {
                Ok(s) => {
                    kiseki_term::outln!("{s:#?}");
                    if s.reset_cause.independent_watchdog {
                        let _ = writeln!(
                            kiseki_term::stdout(),
                            "{}",
                            kiseki_term::notice(
                                "the last reset was the hardware watchdog: the firmware hung or faulted"
                            )
                        );
                    }
                }
                Err(e) => kiseki_term::outln!("system info unavailable: {e}"),
            }
            // A fault raised while no host listened (for example a
            // `TickOverrun` trip) is sent with the next exchange: show it.
            // A link error here does not fail an identify that already
            // printed.
            if let Err(e) = c.pump(Duration::from_millis(50)) {
                kiseki_term::outln!("fault check: {e}");
            }
            for e in c.drain_events() {
                if let kiseki_host::Event::Fault(f) = e {
                    kiseki_term::outln!("fault reported: {f:?}");
                    if let Some(why) = kiseki_machine::lock_out_cause(&f) {
                        kiseki_term::outln!("locked out until reset: {why}");
                    }
                }
            }
        }
        // Answered above, before the schema check.
        Cmd::Bootloader => {}
        Cmd::Clock => {
            let mut m = ClockModel::new(caps.tick_rate_hz, &c.clock().clone());
            for _ in 0..50 {
                let t0 = c.clock().now();
                let s = c.request::<GetClock>(&())?;
                m.add(t0, s.tick, c.clock().now());
                // 4.5 to 5.5 ms apart: a fixed period would meet one phase
                // of a USB link's 1 ms poll frame every time (ksk-23tv).
                let dither = kiseki_host::clock::sample_dither(c.clock());
                c.clock().sleep(Duration::from_micros(4500) + dither);
            }
            let u = m.uncertainty(c.clock().now());
            kiseki_term::outln!(
                "rate {:.1} Hz ({:+.2} ppm), max residual {:.0} ticks (all samples), uncertainty {:.1} us",
                m.rate,
                m.ppm(),
                m.max_residual(),
                u.as_secs_f64() * 1e6
            );
        }
        Cmd::Move {
            motor,
            usteps,
            seconds,
            poll_driver,
        } => move_motor(c, &caps, *motor, *usteps, *seconds, *poll_driver)?,
        Cmd::Motor { action, motor } => {
            let on = *action == cli::Switch::Enable;
            kiseki_term::outln!("{:?}", c.enable_motor(*motor, on)?);
            if on {
                match c.host_timeout(None)? {
                    HostTimeout::Millis(ms) => kiseki_term::outln!(
                        "note: the device releases every driver {} s after the last host message (host-loss timeout); \
                         run `ks-device host-timeout off` first to keep the motor energised after this command exits",
                        f64::from(ms) / 1000.0
                    ),
                    HostTimeout::Off => kiseki_term::outln!(
                        "note: host-loss timeout is off: the motor stays energised until released or the device resets"
                    ),
                }
            }
        }
        Cmd::HostTimeout { value } => {
            let set = match value {
                None => None,
                Some(cli::HostTimeoutArg::Off) => Some(HostTimeout::Off),
                Some(cli::HostTimeoutArg::Seconds(secs)) => Some(HostTimeout::Millis(
                    (secs * 1000.0).round().min(f64::from(u32::MAX)) as u32,
                )),
            };
            match c.host_timeout(set)? {
                HostTimeout::Off => {
                    kiseki_term::outln!(
                        "host-loss timeout: off (drivers are never released on host loss)"
                    )
                }
                HostTimeout::Millis(ms) => kiseki_term::outln!(
                    "host-loss timeout: {} s (motion stops and every driver is released after that long without a host message)",
                    f64::from(ms) / 1000.0
                ),
            }
        }
        Cmd::Driver(d) => driver_cmd(c, d)?,
        Cmd::TickBench(args) => {
            let o = bench::Opts::from_args(args)?;
            bench::main(c, &caps, &o)?;
        }
        Cmd::HaltTest {
            during_motion: true,
            steps,
        } => {
            bench::require_bench(c)?;
            let (lines, ok) = halt_test::during_motion(c, &caps, *steps)?;
            for l in &lines {
                kiseki_term::outln!("{l}");
            }
            if !ok {
                return Err("halt-test --during-motion: a check failed".into());
            }
        }
        Cmd::HaltTest { .. } => {
            bench::require_bench(c)?;
            let t = bench::timing(c, false)?;
            let (lines, ok) = halt_test::HaltTest::from_timing(&t).judge();
            for l in &lines {
                kiseki_term::outln!("{l}");
            }
            if !ok {
                return Err("halt-test: a check failed".into());
            }
        }
        Cmd::Halt => kiseki_term::outln!("{:?}", c.halt()?),
        Cmd::Pwm { index, duty, hold } => {
            let (output, duty, hold) = (*index, *duty, *hold);
            let t = c.thermal_info()?;
            if output >= t.pwm_outputs {
                return Err(format!("the device has {} PWM outputs", t.pwm_outputs).into());
            }
            c.set_pwm(output, duty)?;
            // A topic is fire and forget: one round trip makes sure it
            // arrived before the session ends.
            c.thermal_info()?;
            kiseki_term::outln!(
                "PWM output {output}: duty {duty}/65535 ({:.3} %)",
                f64::from(duty) * 100.0 / 65_535.0
            );
            if hold > 0.0 {
                c.clock().sleep(Duration::from_secs_f64(hold));
            }
        }
        Cmd::Led {
            words,
            repeat,
            every,
        } => {
            let usage = "led info | led <hex bytes, wire order, e.g. 00ff00 ff0000> [--repeat N] [--every MS]";
            let (repeat, every) = (*repeat, *every);
            if words.first().map(String::as_str) == Some("info") {
                kiseki_term::outln!("{:?}", c.led_info()?);
            } else {
                let mut frame = Vec::new();
                for h in words {
                    if h.len() % 2 != 0 {
                        return Err(usage.into());
                    }
                    for k in (0..h.len()).step_by(2) {
                        frame.push(
                            u8::from_str_radix(h.get(k..k + 2).ok_or(usage)?, 16)
                                .map_err(|_| usage)?,
                        );
                    }
                }
                if frame.is_empty() {
                    return Err(usage.into());
                }
                let info = c.led_info()?;
                if info.chains == 0 || frame.len() > usize::from(info.max_bytes) {
                    return Err(format!(
                        "the device drives {} chains of up to {} bytes",
                        info.chains, info.max_bytes
                    )
                    .into());
                }
                // Repeats rotate the frame by one LED-sized step (3
                // bytes) so every frame differs on the analyser.
                for k in 0..repeat {
                    let mut f = frame.clone();
                    let n = f.len();
                    f.rotate_left((usize::try_from(k).unwrap_or(0) * 3) % n);
                    c.led_frame(0, &f)?;
                    if k + 1 < repeat {
                        c.clock().sleep(Duration::from_millis(every));
                    }
                }
                let after = c.led_info()?;
                kiseki_term::outln!(
                    "{repeat} frame(s) of {} bytes; device: frames {}, refused {}",
                    frame.len(),
                    after.frames,
                    after.refused
                );
            }
        }
        Cmd::ClearFault => {
            let cleared = c.clear_fault()?;
            // A locked-out device (a `TickOverrun` or `StepGateClosed`
            // lock-out, ...) answers `None` and sends the fault it holds
            // again (K-662): that is not "no fault".
            let held = c.drain_events().into_iter().rev().find_map(|e| match e {
                kiseki_host::Event::Fault(f) => {
                    kiseki_machine::lock_out_cause(&f).map(|why| (f, why))
                }
                _ => None,
            });
            match (cleared, held) {
                (_, Some((f, why))) => {
                    return Err(format!(
                        "the device is locked out until it is reset: {why} ({f:?}); clear-fault cannot clear it"
                    )
                    .into());
                }
                (Some(f), None) => kiseki_term::outln!("cleared {f:?}"),
                (None, None) => kiseki_term::outln!("no fault was latched"),
            }
        }
        Cmd::Call { path, json } => {
            let args: serde_json::Value = serde_json::from_str(json.as_deref().unwrap_or("null"))?;
            // The schema this binary was built with needs no file (a
            // deployed host has no `schema-out/`, ksk-er11); a device on
            // another schema is resolved from the directory.
            let schema = if info.schema_hash == SCHEMA_HASH {
                kiseki_proto::schema_file::SchemaFile::current()
            } else {
                kiseki_host::load_schema(std::path::Path::new(schema_dir), info.schema_hash)?
            };
            kiseki_term::outln!("{}", kiseki_host::dynamic::call(c, &schema, path, &args)?);
        }
        Cmd::Devices(_)
        | Cmd::Board(_)
        | Cmd::HomeSim { .. }
        | Cmd::Home(_)
        | Cmd::SyncToggle(_) => {
            return Err("this command opens its own devices".into());
        }
    }
    Ok(())
}

/// Enable `motor` (if not already) and wait the driver settle time.
fn enable_and_settle<L: BlockingLink>(c: &mut Client<L>, motor: u8) -> Res
where
    L::Error: std::fmt::Debug,
{
    let was = c
        .request::<Position>(&GetPosition { motor })?
        .map_err(|e| format!("{e:?}"))?
        .enabled;
    c.enable_motor(motor, true)?;
    if !was {
        c.clock().sleep(kiseki_host::tmc2209::ENABLE_SETTLE);
    }
    Ok(())
}

/// Accelerate for a quarter, cruise for half, decelerate for a quarter of
/// `secs`, covering `usteps` microsteps (rounded to the wire grid).
fn move_motor<L: BlockingLink>(
    c: &mut Client<L>,
    caps: &Capabilities,
    motor: u8,
    usteps: f64,
    secs: f64,
    poll: Option<u8>,
) -> Res
where
    L::Error: std::fmt::Debug,
{
    use kiseki_host::motion::decel_to_rest;
    let hz = f64::from(caps.tick_rate_hz) / f64::from(caps.motion_tick_ticks.max(1));
    let total = (secs * hz).round();
    if !(total >= 8.0 && total < f64::from(1u32 << 24)) || !usteps.is_finite() {
        return Err(format!("move: {secs} s is {total} motion ticks (need 8 .. 2^24)").into());
    }
    let q = (total / 4.0).round() as u32;
    let cruise = total as u32 - 2 * q;
    let v = usteps / (f64::from(q) + f64::from(cruise));
    let segs = vec![
        segment_from_poly(0.0, v / f64::from(q), 0.0, q),
        segment_from_poly(v, 0.0, 0.0, cruise),
        decel_to_rest(v, q),
    ];
    enable_and_settle(c, motor)?;
    let mut m = ClockModel::new(caps.tick_rate_hz, &c.clock().clone());
    for _ in 0..20 {
        let t0 = c.clock().now();
        let s = c.request::<GetClock>(&())?;
        m.add(t0, s.tick, c.clock().now());
    }
    let p0 = c
        .request::<Position>(&GetPosition { motor })?
        .map_err(|e| format!("{e:?}"))?
        .position;
    if let Some(pm) = poll {
        return move_polling(c, &m, motor, &segs, pm);
    }
    let mut st = Streamer::new(motor, caps, &m, 0, p0, m.tick_in(Duration::from_millis(50)));
    let r = st.run(c, &segs, 1)?;
    let one = f64::from(1u32 << 20) * f64::from(1u32 << 20) * f64::from(1u32 << 15);
    kiseki_term::outln!(
        "motor {motor}: moved {:.3} microsteps in {secs} s (peak {:.4} usteps/tick), final position {:.3} (bit-exact)",
        (r.final_report.position - p0) as f64 / one,
        v,
        r.final_report.position as f64 / one
    );
    Ok(())
}

/// Queue the whole (3-segment) move at once, then read driver status of
/// `poll` back to back until the motor stops: checks that the driver bus
/// survives the motion tick's load (hardware test 35).
fn move_polling<L: BlockingLink>(
    c: &mut Client<L>,
    m: &ClockModel,
    motor: u8,
    segs: &[WireSegment],
    poll: u8,
) -> Res
where
    L::Error: std::fmt::Debug,
{
    use kiseki_host::tmc2209::{self, MotorBus};
    let start = m.tick_in(Duration::from_millis(50));
    let last = segs.len() - 1;
    for (i, w) in segs.iter().enumerate() {
        let r = if i == 0 {
            c.request::<StartStream>(&StreamStart {
                motor,
                seq: 0,
                start,
                end: last == 0,
                segment: *w,
            })?
        } else {
            let body = EnqueueSegment {
                motor,
                seq: i as u8,
                segment: *w,
            };
            if i == last {
                c.request::<EnqueueEnd>(&body)?
            } else {
                c.request::<Enqueue>(&body)?
            }
        };
        r.map_err(|e| format!("segment {i}: {e:?}"))?;
    }
    let (mut ok, mut errors) = (0u32, Vec::new());
    let mut last_alive = c.clock().now();
    loop {
        // Register and position reads do not restart the device's
        // host-loss timer (ksk-ah7s): keep it fed through a long move.
        if c.clock().elapsed(last_alive) >= kiseki_host::HOST_ALIVE_INTERVAL {
            c.send_alive()?;
            last_alive = c.clock().now();
        }
        match tmc2209::status(&mut MotorBus::new(c, poll)?) {
            Ok(_) => ok += 1,
            Err(e) => errors.push(e.to_string()),
        }
        let p = c
            .request::<Position>(&GetPosition { motor })?
            .map_err(|e| format!("{e:?}"))?;
        if !p.moving && ok + errors.len() as u32 > 2 {
            break;
        }
    }
    kiseki_term::outln!(
        "motor {motor} moved; {ok} driver status reads of motor {poll} ok, {} failed",
        errors.len()
    );
    for e in &errors {
        kiseki_term::outln!("  {e}");
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err("driver bus errors during motion".into())
    }
}

/// Register by name or number (`0x6c`, `108`).
pub(crate) fn parse_reg(s: &str) -> Result<u8, String> {
    use kiseki_host::tmc2209::reg;
    let named = [
        ("gconf", reg::GCONF),
        ("gstat", reg::GSTAT),
        ("ifcnt", reg::IFCNT),
        ("slaveconf", reg::SLAVECONF),
        ("ioin", reg::IOIN),
        ("ihold_irun", reg::IHOLD_IRUN),
        ("tpowerdown", reg::TPOWERDOWN),
        ("chopconf", reg::CHOPCONF),
        ("drv_status", reg::DRV_STATUS),
    ];
    let l = s.to_ascii_lowercase();
    if let Some((_, r)) = named.iter().find(|(n, _)| *n == l) {
        return Ok(*r);
    }
    parse_u32(s)
        .ok()
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| {
            format!(
                "register `{s}`: a name ({}) or a number",
                named.map(|n| n.0).join(", ")
            )
        })
}

pub(crate) fn parse_u32(s: &str) -> Result<u32, String> {
    let r = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(&h.replace('_', ""), 16),
        None => s.replace('_', "").parse(),
    };
    r.map_err(|e| format!("`{s}`: {e}"))
}

/// Sense resistor of the `motor`-th stepper (board order) in a board file.
fn board_sense(file: &str, motor: u8) -> Result<f64, String> {
    let b = kiseki_board::Board::load(file).map_err(|e| format!("{file}: {e}"))?;
    let st = b
        .resources
        .iter()
        .filter_map(|r| match &r.kind {
            kiseki_board::model::ResourceKind::Stepper(s) => Some(s),
            _ => None,
        })
        .nth(usize::from(motor))
        .ok_or_else(|| format!("{file}: no stepper {motor}"))?;
    st.driver
        .as_ref()
        .and_then(|d| d.sense_ohm)
        .ok_or_else(|| format!("{file}: stepper {motor} has no driver sense-ohm"))
}

fn driver_cmd<L: BlockingLink>(c: &mut Client<L>, cmd: &DriverCmd) -> Res
where
    L::Error: std::fmt::Debug,
{
    use kiseki_host::tmc2209::{self, Chopper, MotorBus, Settings};
    let motor: u8 = match cmd {
        DriverCmd::Attach { .. } => 0,
        DriverCmd::Info { motor }
        | DriverCmd::Read { motor, .. }
        | DriverCmd::Write { motor, .. }
        | DriverCmd::Status { motor }
        | DriverCmd::Unconfigure { motor }
        | DriverCmd::Setup { motor, .. } => *motor,
    };
    // A TMC5160 (SPI) on this motor: write and status take its path.
    let spi = !matches!(cmd, DriverCmd::Attach { .. } | DriverCmd::Info { .. })
        && c.driver_info(motor)?
            .is_some_and(|i| i.kind == kiseki_proto::DriverKind::Tmc5160);
    match cmd {
        DriverCmd::Attach { .. } => {
            return Err(
                "`driver attach` is gone: the drivers of an image are fixed when it is built (board file plus the printer config's socket modules); build it with `cargo fw build --config <printer config> --device <name>`, or for a bare board `cargo fw build --board <board-id> --config-node 'firmware { socket-modules \"<socket>=tmc2209\" }'`"
                    .into(),
            );
        }
        DriverCmd::Info { .. } => match c.driver_info(motor)? {
            Some(i) => kiseki_term::outln!("motor {motor}: {:?} at address {}", i.kind, i.address),
            None => kiseki_term::outln!("motor {motor}: no driver register bus"),
        },
        DriverCmd::Read { reg: r, .. } => {
            let r = *r;
            let v = c.read_driver_reg(motor, r)?;
            kiseki_term::outln!("motor {motor} reg {r:#04x} = {v:#010x} ({v})");
        }
        DriverCmd::Write {
            reg: r, value: v, ..
        } if spi => {
            // SPI: the device checks the mirrored value; no write counter.
            let (r, v) = (*r, *v);
            c.write_driver_reg(motor, r, v)?;
            kiseki_term::outln!("motor {motor} reg {r:#04x} <- {v:#010x} (mirrored back)");
        }
        DriverCmd::Status { .. } if spi => {
            let checked = kiseki_host::tmc5160::check_status(c, motor);
            match checked {
                Ok(st) => kiseki_term::outln!(
                    "motor {motor}: GSTAT {:#x}, DRV_STATUS {:#010x} (standstill {}, stealth {}, CS_ACTUAL {}); {}",
                    st.gstat,
                    st.drv_status,
                    st.standstill(),
                    st.stealth(),
                    st.cs_actual(),
                    match st.check() {
                        Ok(()) => "status ok".to_string(),
                        Err(e) => e.to_string(),
                    }
                ),
                Err(e) => kiseki_term::outln!("{e}"),
            }
        }
        DriverCmd::Write {
            reg: r, value: v, ..
        } => {
            let (r, v) = (*r, *v);
            let n = tmc2209::write_checked(&mut MotorBus::new(c, motor)?, r, v)?;
            kiseki_term::outln!("motor {motor} reg {r:#04x} <- {v:#010x}, IFCNT now {n}");
        }
        DriverCmd::Status { .. } => {
            let st = tmc2209::status(&mut MotorBus::new(c, motor)?)?;
            let checked = tmc2209::check_status(c, motor);
            kiseki_term::outln!(
                "motor {motor}: GSTAT {:#x} (reset {}, drv_err {}, uv_cp {}), DRV_STATUS {:#010x} (standstill {}, stealth {}, CS_ACTUAL {}, otpw {}, ot {}, s2g {}, s2vs {}, open load {})",
                st.gstat,
                st.reset(),
                st.drv_err(),
                st.uv_cp(),
                st.drv_status,
                st.standstill(),
                st.stealth(),
                st.cs_actual(),
                st.overtemperature_warning(),
                st.overtemperature(),
                st.short_to_ground(),
                st.low_side_short(),
                st.open_load()
            );
            match checked {
                Ok(_) => kiseki_term::outln!("status ok"),
                Err(e) => kiseki_term::outln!("{e}"),
            }
        }
        DriverCmd::Setup {
            current,
            hold,
            microsteps,
            spreadcycle,
            no_interpolate,
            sense_ohm,
            board,
            ..
        } => {
            let mut s = Settings::new(0.0, 0.0);
            if let Some(h) = hold {
                s.hold_fraction = *h;
            }
            if let Some(m) = microsteps {
                s.microsteps = *m;
            }
            if *spreadcycle {
                s.chopper = Chopper::SpreadCycle;
            }
            if *no_interpolate {
                s.interpolate = false;
            }
            s.run_current = current.ok_or("driver setup needs --current <A rms>")?;
            s.sense_ohm = match sense_ohm {
                Some(r) => *r,
                None => board_sense(board, motor)?,
            };
            if spi {
                let a = kiseki_host::tmc5160::setup(c, motor, &s)?;
                kiseki_term::outln!(
                    "motor {motor}: TMC5160 run {:.3} A, hold {:.3} A rms (sense {} ohm), {} microsteps, {:?}; GCONF {:#010x} CHOPCONF {:#010x} GLOBALSCALER {} IHOLD_IRUN {:#010x}; was reset {}",
                    a.registers.run_current,
                    a.registers.hold_current,
                    s.sense_ohm,
                    s.microsteps,
                    s.chopper,
                    a.registers.gconf,
                    a.registers.chopconf,
                    a.registers.globalscaler,
                    a.registers.ihold_irun,
                    a.was_reset
                );
                return Ok(());
            }
            let a = tmc2209::setup(c, motor, &s)?;
            kiseki_term::outln!(
                "motor {motor}: run {:.3} A, hold {:.3} A rms (sense {} ohm), {} microsteps{}, {:?}; GCONF {:#010x} CHOPCONF {:#010x} IHOLD_IRUN {:#010x}; IFCNT {}; was reset {}",
                a.registers.run_current,
                a.registers.hold_current,
                s.sense_ohm,
                s.microsteps,
                if s.interpolate { " (interpolated)" } else { "" },
                s.chopper,
                a.registers.gconf,
                a.registers.chopconf,
                a.registers.ihold_irun,
                a.ifcnt,
                a.was_reset
            );
        }
        DriverCmd::Unconfigure { .. } => {
            c.set_driver_configured(motor, false)?;
            kiseki_term::outln!("motor {motor}: marked unconfigured (and released)");
        }
    }
    Ok(())
}

/// `board check --effective`: the merged board file on standard output,
/// then `board check`'s checks of it (its warnings and errors, no summary).
fn board_effective(file: &str) -> Res {
    let text = kiseki_board::Board::effective(file).map_err(|e| board_errors(file, e))?;
    kiseki_term::out!("{text}");
    let b = kiseki_board::Board::load(file).map_err(|e| board_errors(file, e))?;
    board_diagnostics(file, &b)
}

/// Print a board file's errors; the error that ends the command.
fn board_errors(file: &str, e: kiseki_board::Error) -> Box<dyn std::error::Error> {
    kiseki_term::errln!("{e}");
    format!("{} error(s) in {file}", e.0.len()).into()
}

/// What `board check` reports of a board that loads: its warnings, and the
/// errors of its eddy-probe values (read by the printer config's parser;
/// kiseki-board checks only their names).
fn board_diagnostics(file: &str, b: &kiseki_board::Board) -> Res {
    if !b.warnings.is_empty() {
        use kiseki_term::Term as _;
        let mut t = kiseki_term::StdTerm::stderr();
        t.gap();
        for w in &b.warnings {
            t.message(&w.message(kiseki_term::Level::Warning));
        }
    }
    let probe_errs = kiseki_config::eddy_probe::check_board_probes(b);
    if !probe_errs.is_empty() {
        return Err(board_errors(file, kiseki_board::Error(probe_errs)));
    }
    Ok(())
}

/// `board check <file>`: load, resolve and validate a board file.
fn board_check(file: &str) -> Res {
    match kiseki_board::Board::load(file) {
        Ok(b) => {
            kiseki_term::outln!(
                "{}: {} ({} {})",
                b.id,
                b.info.name,
                b.info.vendor,
                b.info.revision
            );
            kiseki_term::outln!("  hash      {:016x}", b.hash());
            let m = &b.mcu;
            let hse = m
                .hse_hz
                .map_or("internal".to_string(), |h| format!("HSE {h} Hz"));
            kiseki_term::outln!(
                "  mcu       {}, {} KiB flash, app at +{:#x}, {hse}",
                m.chip,
                m.flash_kib,
                m.app_offset()
            );
            let links: Vec<&str> = b.links.iter().map(|l| l.name.as_str()).collect();
            kiseki_term::outln!("  links     {} (default {})", links.join(", "), links[0]);
            let buses: Vec<&str> = b.buses.iter().map(|x| x.name.as_str()).collect();
            kiseki_term::outln!("  buses     {}", buses.join(", "));
            for r in &b.resources {
                let pin = r.kind.pin().map_or(String::new(), |p| format!(" {p}"));
                kiseki_term::outln!("  {:<13} {}{pin}", r.kind.node_type(), r.name);
            }
            kiseki_term::outln!("  jumpers   {}, shared {}", b.jumpers.len(), b.shared.len());
            for p in &b.eddy_probes {
                kiseki_term::outln!(
                    "  eddy-probe    {} on {}: {}",
                    p.name,
                    p.bus,
                    p.children.join("; ")
                );
            }
            board_diagnostics(file, &b)?;
            for l in &b.links {
                let choices = kiseki_board::DeviceChoices {
                    link: Some(l.name.clone()),
                    ..Default::default()
                };
                let Ok(d) = b.resolve(&choices) else { continue };
                let t: Vec<String> = d
                    .input_table()
                    .iter()
                    .take(kiseki_board::MAX_INPUTS)
                    .enumerate()
                    .map(|(i, s)| {
                        let mut x = format!("{i}:{}", s.name);
                        if s.external_pull != kiseki_board::model::Pull::None {
                            x += &format!(" ext-{}", s.external_pull.as_str());
                        }
                        if s.pull != kiseki_board::model::Pull::None {
                            x += &format!(" pull-{}", s.pull.as_str());
                        }
                        x
                    })
                    .collect();
                kiseki_term::outln!(
                    "  link {}: device base build hash (board and link) {:016x}, inputs {}: {}",
                    l.name,
                    d.build_hash(),
                    t.len(),
                    t.join(", ")
                );
            }
            Ok(())
        }
        Err(e) => Err(board_errors(file, e)),
    }
}

/// Home motor 0 of a simulated mainboard against an endstop on a simulated
/// toolhead (input closes at 2000 µsteps), relayed through the host.
fn home_sim(delay: Duration) -> Res {
    use kiseki_host::motion::decel_to_rest;
    use kiseki_host::relay::Hub;
    use kiseki_host::trigger::{Device, MotorMove, TriggerSource, TriggeredMove, run};
    use kiseki_sim::{InputSource, SimConfig};
    let mut hub = Hub::new();
    let mut sims = Vec::new();
    let mut devs = Vec::new();
    for drift in [75.0, -120.0] {
        let (h, d) = kiseki_link::mem::link_pair(255);
        h.delay_handle().set(delay);
        d.delay_handle().set(delay);
        sims.push(kiseki_sim::spawn(
            d,
            SimConfig {
                drift_ppm: drift,
                ..SimConfig::default()
            },
        ));
        let mut dev = Device::connect(Client::new(hub.attach(h)?), 24)?;
        kiseki_host::tmc2209::setup_all(
            &mut dev.client,
            &kiseki_host::tmc2209::Settings::new(0.11, 0.5),
        )?;
        let caps = dev.info.caps;
        for m in (0..caps.motors).filter(|&m| m >= 8 || caps.unavailable_motors & (1 << m) == 0) {
            dev.client.enable_motor(m, true)?;
        }
        for i in 0..dev.info.caps.inputs {
            dev.client.configure_input(i, Some(InputPull::None))?;
        }
        devs.push(dev);
    }
    sims[1].set_input(
        0,
        InputSource::Motor {
            outputs: sims[0].outputs_handle(),
            clock: sims[0].clock(),
            motor: 0,
            steps: 2000,
            above: true,
        },
    );
    let segs = vec![
        segment_from_poly(0.0, 0.01, 0.0, 100),
        segment_from_poly(1.0, 0.0, 0.0, 3900),
        decel_to_rest(1.0, 100),
    ];
    let mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 1 },
        vec![MotorMove {
            device: 0,
            motor: 0,
            segments: segs,
        }],
        TriggerSource {
            device: 1,
            condition: TriggerCondition::Digital {
                input: 0,
                level: true,
                min_ticks: 0,
            },
        },
    );
    let rep = run(&mv, &mut devs, Some(&hub))?;
    kiseki_term::outln!("{rep:#?}");
    if let Some(l) = rep.stop_latency() {
        kiseki_term::outln!("stop latency {:.3} ms", l * 1e3);
    }
    let one = f64::from(1u32 << 20) * f64::from(1u32 << 20) * f64::from(1u32 << 15);
    for m in &rep.motors {
        kiseki_term::outln!(
            "motor {}/{}: at trigger {:.3} usteps, final {:.3}, overshoot {:.3}",
            m.device,
            m.motor,
            m.at_trigger.map_or(f64::NAN, |p| p as f64 / one),
            m.final_position as f64 / one,
            m.overshoot.map_or(f64::NAN, |p| p as f64 / one)
        );
    }
    drop(devs);
    drop(hub);
    for s in sims {
        let _ = s.stop();
    }
    Ok(())
}

/// Options of `home`.
#[derive(Debug, Default)]
struct HomeOpts {
    sensor_serial: Option<String>,
    sensor_can: Option<String>,
    // CAN only on Linux (SocketCAN).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    sensor_id: Option<String>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    can: can_open::CanFlags,
    motor_serial: Option<String>,
    motors: Vec<u8>,
    distance: f64,
    speed: f64,
    accel: Option<f64>,
    input: u8,
    level: bool,
    keepalive: Option<Duration>,
    rt_priority: Option<u8>,
}

/// The checked options of `home` from its command line and the CAN flags.
fn home_opts(a: &cli::HomeArgs, can: can_open::CanFlags) -> Result<HomeOpts, String> {
    let num = |v: Option<f64>, n: &str| -> Result<f64, String> {
        match v {
            Some(v) if v.is_finite() => Ok(v),
            Some(v) => Err(format!("{n}: bad number {v}")),
            None => Ok(0.0),
        }
    };
    let o = HomeOpts {
        sensor_serial: a.sensor_serial.clone(),
        sensor_can: a.sensor_can.clone(),
        sensor_id: a.sensor_id.clone(),
        can,
        motor_serial: a.motor_serial.clone(),
        motors: a.motors.clone(),
        distance: num(a.distance, "--distance")?,
        speed: num(a.speed, "--speed")?,
        accel: a.accel.map(|v| num(Some(v), "--accel")).transpose()?,
        input: a.input,
        level: a.level == cli::Level::High,
        keepalive: a
            .keepalive_ms
            .map(|v| {
                num(Some(v), "--keepalive-ms")
                    .and_then(|v| Duration::try_from_secs_f64(v / 1e3).map_err(|e| e.to_string()))
            })
            .transpose()?,
        rt_priority: a.rt_priority,
    };
    if o.motor_serial.is_none() || (o.sensor_serial.is_none() == o.sensor_can.is_none()) {
        return Err("home: need --motor-serial and one of --sensor-serial / --sensor-can".into());
    }
    if o.motors.is_empty() || o.distance == 0.0 || o.speed <= 0.0 {
        return Err("home: need --motors, a nonzero --distance and a positive --speed".into());
    }
    Ok(o)
}

/// Trapezoid from rest to rest over `distance` µsteps at up to `speed`
/// µsteps/s (ramps at `accel`, default reaching `speed` in 0.1 s), in the
/// device's motion ticks.
fn home_segments(caps: &Capabilities, o: &HomeOpts) -> Result<Vec<WireSegment>, String> {
    use kiseki_host::motion::decel_to_rest;
    let hz = f64::from(caps.tick_rate_hz) / f64::from(caps.motion_tick_ticks.max(1));
    let v = o.speed / hz * o.distance.signum();
    let accel = o.accel.unwrap_or(o.speed / 0.1);
    if accel <= 0.0 {
        return Err("home: --accel must be positive".into());
    }
    let ramp = ((o.speed / accel) * hz).ceil().max(1.0);
    let cruise = (o.distance.abs() / v.abs() - ramp).round();
    // One segment each; the evaluator takes durations up to 2^24.
    let max = f64::from(1u32 << 24);
    if cruise < 1.0 || cruise > max || ramp > max {
        return Err(format!(
            "home: {} usteps at {} usteps/s does not fit a ramp of {ramp} motion ticks plus a cruise (need a longer distance or a higher accel)",
            o.distance, o.speed
        ));
    }
    let (ramp, cruise) = (ramp as u32, cruise as u32);
    Ok(vec![
        segment_from_poly(0.0, v / f64::from(ramp), 0.0, ramp),
        segment_from_poly(v, 0.0, 0.0, cruise),
        decel_to_rest(v, ramp),
    ])
}

/// `home`: a triggered move across two real devices (see the usage).
fn home(o: &HomeOpts) -> Res {
    use kiseki_host::relay::{Hub, HubConfig};
    use kiseki_host::trigger::{Device, Keepalive, MotorMove, TriggerSource, TriggeredMove, run};
    let mut hub = Hub::with_config(HubConfig {
        rt_priority: o.rt_priority,
    });
    let motor_path = o.motor_serial.as_deref().ok_or("--motor-serial")?;
    let mut devs = vec![Device::connect(
        Client::new(hub.attach(kiseki_link::serial::SerialLink::open(motor_path)?)?),
        24,
    )?];
    let sensor = match (&o.sensor_serial, &o.sensor_can) {
        (Some(p), _) if p == motor_path => 0,
        (Some(p), _) => {
            let l = hub.attach(kiseki_link::serial::SerialLink::open(p)?)?;
            devs.push(Device::connect(Client::new(l), 24)?);
            1
        }
        #[cfg(target_os = "linux")]
        (None, Some(ifname)) => {
            let link = can_open::CanBuses::default().open(ifname, o.sensor_id.as_deref(), o.can)?;
            let l = hub.attach(link)?;
            devs.push(Device::connect(Client::new(l), 24)?);
            1
        }
        #[cfg(not(target_os = "linux"))]
        (None, Some(_)) => return Err("--sensor-can needs SocketCAN (Linux only)".into()),
        (None, None) => return Err("no sensor device".into()),
    };
    for (n, r) in hub.rt_status() {
        if let Err(e) = r {
            kiseki_term::outln!("note: {n}: real-time scheduling refused ({e}); running normally");
        }
    }
    let caps = devs[0].info.caps;
    let segs = home_segments(&caps, o)?;
    // Debug tool: the sensor input as the board leaves it (no MCU pull).
    devs[sensor]
        .client
        .configure_input(o.input, Some(InputPull::None))?;
    for &m in &o.motors {
        enable_and_settle(&mut devs[0].client, m)?;
    }
    let mut mv = TriggeredMove::new(
        GroupRef { group: 1, seq: 1 },
        o.motors
            .iter()
            .map(|&motor| MotorMove {
                device: 0,
                motor,
                segments: segs.clone(),
            })
            .collect(),
        TriggerSource {
            device: sensor,
            condition: TriggerCondition::Digital {
                input: o.input,
                level: o.level,
                min_ticks: 0,
            },
        },
    );
    if let Some(t) = o.keepalive {
        mv.keepalive = Keepalive {
            interval: t / 5,
            timeout: t,
        };
    }
    let rep = run(&mv, &mut devs, (sensor != 0).then_some(&hub))?;
    kiseki_term::outln!("{rep:#?}");
    if let Some(l) = rep.stop_latency() {
        kiseki_term::outln!("stop latency {:.3} ms", l * 1e3);
    }
    for r in hub.relay_log() {
        if let Some(s) = r.sent() {
            kiseki_term::outln!(
                "host relay: Triggered read -> stop written {:.3} ms",
                s.duration_since(r.received).as_secs_f64() * 1e3
            );
        }
    }
    let one = f64::from(1u32 << 20) * f64::from(1u32 << 20) * f64::from(1u32 << 15);
    for m in &rep.motors {
        kiseki_term::outln!(
            "motor {}/{}: at trigger {:.3} usteps, final {:.3}, overshoot {:.3}",
            m.device,
            m.motor,
            m.at_trigger.map_or(f64::NAN, |p| p as f64 / one),
            m.final_position as f64 / one,
            m.overshoot.map_or(f64::NAN, |p| p as f64 / one)
        );
    }
    kiseki_term::outln!(
        "motors left enabled (ks-device --serial {motor_path} motor disable N to release)"
    );
    Ok(())
}

/// Attach `--X-serial PATH` or `--X-can IFNAME [--X-id ID]` (given as
/// `serial`, `can`, `id`) to `hub`; CAN devices are found by discovery
/// (`can_open`).
fn attach_named(
    hub: &mut kiseki_host::relay::Hub,
    #[cfg(target_os = "linux")] buses: &mut can_open::CanBuses,
    (serial, can, id): (&Option<String>, &Option<String>, &Option<String>),
    flags: can_open::CanFlags,
    x: &str,
) -> Result<kiseki_host::relay::HubLink, Box<dyn std::error::Error>> {
    if let Some(p) = serial {
        return Ok(hub.attach(kiseki_link::serial::SerialLink::open(p)?)?);
    }
    #[cfg(target_os = "linux")]
    if let Some(i) = can {
        let link = buses.open(i, id.as_deref(), flags)?;
        return Ok(hub.attach(link)?);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (can, id, flags);
    Err(format!("need --{x}-serial PATH or --{x}-can IFNAME [--{x}-id ID] (CAN on Linux)").into())
}

/// `sync-toggle`: see the usage.
fn sync_toggle(a: &cli::SyncArgs, flags: can_open::CanFlags) -> Res {
    use kiseki_host::relay::Hub;
    use kiseki_host::trigger::Device;
    let pins = [
        a.pin_a.ok_or("sync-toggle: need --pin-a")?,
        a.pin_b.ok_or("sync-toggle: need --pin-b")?,
    ];
    let count = a.count;
    let period = Duration::from_millis(a.period_ms);
    let mut hub = Hub::new();
    #[cfg(target_os = "linux")]
    let mut buses = can_open::CanBuses::default();
    let la = attach_named(
        &mut hub,
        #[cfg(target_os = "linux")]
        &mut buses,
        (&a.a_serial, &a.a_can, &a.a_id),
        flags,
        "a",
    )?;
    let lb = attach_named(
        &mut hub,
        #[cfg(target_os = "linux")]
        &mut buses,
        (&a.b_serial, &a.b_can, &a.b_id),
        flags,
        "b",
    )?;
    let mut devs = [
        Device::connect(Client::new(la), 24)?,
        Device::connect(Client::new(lb), 24)?,
    ];
    kiseki_term::outln!(
        "round, host-predicted uncertainty A, B (us); measure edge B - edge A on the analyser"
    );
    for k in 0..count {
        for d in devs.iter_mut() {
            d.sync_clock(8, Duration::from_millis(2))?;
        }
        let clk = devs[0].client.clock().clone();
        let at = clk.now() + period / 2;
        let mut u = [0.0; 2];
        for (i, d) in devs.iter_mut().enumerate() {
            let tick = d.clock.tick_at(at) as u32;
            u[i] = d.clock.uncertainty(at).as_secs_f64() * 1e6;
            d.client
                .request::<ScheduleToggleEp>(&ScheduleToggle { pin: pins[i], tick })?
                .map_err(|e| format!("device {i}: {e:?}"))?;
        }
        kiseki_term::outln!("{k}, {:.1}, {:.1}", u[0], u[1]);
        clk.sleep(period);
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    use std::io::Write as _;
    match real_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(
                kiseki_term::stderr(),
                "{}: {e}",
                kiseki_term::failure("error")
            );
            std::process::ExitCode::FAILURE
        }
    }
}

fn real_main() -> Res {
    let cli = cli::parse();
    cli.check_or_exit();
    let t = &cli.transport;
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let can_flags = can_open::CanFlags {
        force: t.force_can_reset,
        fixed: t.can_fixed_ids,
        bitrate: t.bitrate,
    };
    // The commands that open their own devices.
    match &cli.cmd {
        Some(Cmd::Devices(a)) => return devices_cmd::main(a, &t.can, t.bitrate),
        Some(Cmd::Board(cli::BoardCmd::Check { file, effective })) => {
            return if *effective {
                board_effective(file)
            } else {
                board_check(file)
            };
        }
        Some(Cmd::SyncToggle(a)) => return sync_toggle(a, can_flags),
        Some(Cmd::Home(a)) => return home(&home_opts(a, can_flags)?),
        Some(Cmd::HomeSim { delay_ms }) => {
            let d = Duration::try_from_secs_f64(delay_ms / 1e3)
                .map_err(|e| format!("home-sim: {e}"))?;
            return home_sim(d);
        }
        _ => {}
    }
    let cmd = cli.cmd.unwrap_or(Cmd::Identify);
    let schema_dir = t.schema_dir.clone();
    // Refused here, before any transport is opened or anything is sent.
    if let Cmd::TickBench(a) = &cmd {
        bench::Opts::from_args(a)?;
    }
    let sim = t.sim;
    let (serial, can) = (t.serial.clone(), t.can.first().cloned());
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let can_id = t.id.clone();
    if sim {
        // One simulated device in virtual time. `tick-bench` gets the bench
        // image (four UART motors); every other command the normal one.
        use kiseki_link::canlink::CanLink;
        let bench = matches!(cmd, Cmd::TickBench(_));
        let clock = kiseki_time::World::new(1);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let config = if bench {
            kiseki_sim::SimConfig {
                bench: true,
                // A chain, so `led` and `tick-bench --leds` can be tried.
                neopixel: true,
                resources: kiseki_sim::SimResources {
                    motors: kiseki_sim::SimResources::uart_motors(4),
                    ..kiseki_sim::SimResources::default()
                },
                ..kiseki_sim::SimConfig::default()
            }
        } else {
            kiseki_sim::SimConfig {
                // A chain, so `led` can be tried.
                neopixel: true,
                ..kiseki_sim::SimConfig::default()
            }
        };
        let sim =
            kiseki_sim::spawn_virtual(CanLink::with_clock(d, 0x101, 0x100, clock.clone()), config);
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock));
        let r = run(&mut c, &cmd, &schema_dir, None);
        drop(c);
        let s = sim.stop();
        r?;
        return Ok(s?);
    }
    if let Some(path) = serial {
        let link = match t.baud {
            None => kiseki_link::serial::SerialLink::open(&path)?,
            Some(baud) => {
                let link = kiseki_link::serial::SerialLink::open_at(&path, baud)?;
                if let Some(q) = uart_quiet(t.baud, t.uart_quiet) {
                    kiseki_term::outln!(
                        "UART device {path} at {baud} baud: silent for {:.0} s first, so that a previous host's session ends on it (--uart-quiet 0 skips this)",
                        q.as_secs_f64()
                    );
                    kiseki_time::Clock::real().sleep(q);
                }
                link
            }
        };
        return run(&mut Client::new(link), &cmd, &schema_dir, Some(&path));
    }
    match can {
        // A transport is named (the checks above) and it is not serial or sim.
        None => Err("no device given".into()),
        #[cfg(target_os = "linux")]
        Some(ifname) => {
            // Bring the bus up and talk to the device with this id (or the
            // only one); `--can-fixed-ids`: the fixed node-0 pair (debug).
            let link = can_open::CanBuses::default().open(&ifname, can_id.as_deref(), can_flags)?;
            run(&mut Client::new(link), &cmd, &schema_dir, None)
        }
        #[cfg(not(target_os = "linux"))]
        Some(_) => Err("--can needs SocketCAN (Linux only)".into()),
    }
}

#[cfg(test)]
mod uart_quiet_tests {
    use super::uart_quiet;
    use std::time::Duration;

    #[test]
    fn quiet_period() {
        assert_eq!(uart_quiet(None, None), None);
        assert_eq!(uart_quiet(None, Some(3.0)), None);
        assert_eq!(
            uart_quiet(Some(250_000), None),
            Some(Duration::from_secs(7))
        );
        assert_eq!(uart_quiet(Some(250_000), Some(0.0)), None);
        assert_eq!(
            uart_quiet(Some(250_000), Some(12.5)),
            Some(Duration::from_millis(12_500))
        );
    }
}

#[cfg(test)]
mod pwm_duty_tests {
    use crate::cli::parse_pwm_duty;

    #[test]
    fn forms() {
        assert_eq!(parse_pwm_duty("0"), Some(0));
        assert_eq!(parse_pwm_duty("1"), Some(65_535));
        assert_eq!(parse_pwm_duty("100%"), Some(65_535));
        assert_eq!(parse_pwm_duty("1/255"), Some(257));
        assert_eq!(parse_pwm_duty("10%"), Some(6_554));
        assert_eq!(parse_pwm_duty("0.5"), Some(32_768));
        assert_eq!(parse_pwm_duty("99%"), Some(64_880));
        assert_eq!(parse_pwm_duty("1.5"), None);
        assert_eq!(parse_pwm_duty("1/0"), None);
        assert_eq!(parse_pwm_duty("-1%"), None);
        assert_eq!(parse_pwm_duty("x"), None);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod led_cmd_tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser as _;
    use kiseki_link::canlink::CanLink;
    use kiseki_sim::{SimConfig, spawn_virtual};

    /// The command of `ks-device --sim WORDS`, through the real parser.
    fn cmd(words: &[&str]) -> Cmd {
        Cli::try_parse_from(
            ["ks-device", "--sim"]
                .into_iter()
                .chain(words.iter().copied()),
        )
        .unwrap()
        .cmd
        .unwrap()
    }

    /// `call` on a host with no schema file (a deployed one): the schema
    /// built into the binary serves a device on the same hash (ksk-er11).
    #[test]
    fn call_needs_no_schema_file_for_the_built_in_schema() {
        let clock = kiseki_time::World::new(5);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let _sim = spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            SimConfig::default(),
        );
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
        run(
            &mut c,
            &cmd(&["call", "kiseki/system/info"]),
            "/nonexistent-schema-dir",
            None,
        )
        .unwrap();
    }

    /// K-662: `clear-fault` on a locked-out device (here `StepGateClosed`,
    /// the precise-dma lock-out) says it is locked out until reset and
    /// fails, not "no fault was latched"; with nothing latched it says so.
    #[test]
    fn clear_fault_on_a_locked_out_device_names_the_lock_out() {
        let clock = kiseki_time::World::new(6);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let sim = spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            SimConfig::default(),
        );
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
        run(
            &mut c,
            &cmd(&["clear-fault"]),
            "/nonexistent-schema-dir",
            None,
        )
        .unwrap();
        sim.inject_fault(
            kiseki_proto::Fault {
                source: kiseki_proto::FaultSource::System,
                code: kiseki_proto::FaultCode::StepGateClosed,
                severity: kiseki_proto::Severity::Shutdown,
                tick: 0,
                detail: 3,
            },
            true,
        );
        let e = run(
            &mut c,
            &cmd(&["clear-fault"]),
            "/nonexistent-schema-dir",
            None,
        )
        .unwrap_err();
        let e = e.to_string();
        assert!(
            e.contains("locked out until it is reset") && e.contains("dead-man gate closed"),
            "{e}"
        );
    }

    /// K-924: `bootloader` on a device whose image has another schema (and,
    /// first, none of the chip-id message): no schema refusal, a notice
    /// with both hashes, the frozen request accepted, the device leaves.
    #[test]
    fn bootloader_on_another_schema_is_sent() {
        use kiseki_board::build_word::LinkCode;
        let uuid = identity::katapult_can_uuid(identity::uid_hash(&[1, 2, 3, 4]));
        let hex: String = uuid.iter().map(|b| format!("{b:02x}")).collect();
        for chip_id in [true, false] {
            let clock = kiseki_time::World::new(7);
            let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
            let mut cfg = SimConfig::default();
            cfg.resources.schema_hash = SCHEMA_HASH ^ 1;
            cfg.resources.chip_id = chip_id;
            // An EBB36 CAN image's build word: the chip id is read first.
            cfg.resources.board_hash = 0x0078_0885_0bad_0001;
            cfg.unique_id = vec![1, 2, 3, 4];
            let sim = spawn_virtual(CanLink::with_clock(d, 0x101, 0x100, clock.clone()), cfg);
            let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
            assert!(c.identify().is_err(), "the schema check refuses the rest");
            let (lines, chip) = bootloader(&mut c, None).unwrap();
            let all = lines.join("\n");
            assert!(
                all.contains("another schema")
                    && all.contains(&format!("{:#018x}", SCHEMA_HASH ^ 1))
                    && all.contains(&format!("{SCHEMA_HASH:#018x}"))
                    && all.contains("support the axes")
                    && all.contains("resetting into Simulated"),
                "{all}"
            );
            // The build word decoded as CAN, so the chip id was asked for;
            // the hints a Katapult image would print follow from it.
            let can = Some(LinkCode::Can);
            let hints = next_hints(Some(BootloaderKind::Katapult), can, &chip, None).join("\n");
            if chip_id {
                assert_eq!(chip, Chip::Uuid(uuid));
                assert!(
                    hints.contains(&format!("--katapult-uuid {hex} --yes")),
                    "{hints}"
                );
            } else {
                assert_eq!(chip, Chip::NoMessage);
                assert!(
                    hints.contains("--katapult-uuid <UUID>")
                        && hints.contains("no chip-id message"),
                    "{hints}"
                );
            }
            clock.sleep(Duration::from_millis(50));
            assert!(sim.is_finished(), "chip id {chip_id}: the device left");
        }
        // Through the parser too.
        let clock = kiseki_time::World::new(7);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let mut cfg = SimConfig::default();
        cfg.resources.schema_hash = SCHEMA_HASH ^ 1;
        let sim = spawn_virtual(CanLink::with_clock(d, 0x101, 0x100, clock.clone()), cfg);
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
        run(&mut c, &cmd(&["bootloader"]), "", None).unwrap();
        clock.sleep(Duration::from_millis(50));
        assert!(sim.is_finished());
    }

    /// An image older than the bootloader request (2026-12-03): the
    /// unknown-key reply is an error naming the date; the device stays.
    #[test]
    fn bootloader_on_an_image_older_than_the_request() {
        let clock = kiseki_time::World::new(7);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let mut cfg = SimConfig::default();
        cfg.resources.schema_hash = SCHEMA_HASH ^ 1;
        cfg.resources.chip_id = false;
        cfg.resources.bootloader_request = false;
        cfg.resources.board_hash = 0x0078_0885_0bad_0001;
        let sim = spawn_virtual(CanLink::with_clock(d, 0x101, 0x100, clock.clone()), cfg);
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
        let e = bootloader(&mut c, None).unwrap_err().to_string();
        assert!(
            e.contains("does not know the bootloader request") && e.contains("2026-12-03"),
            "{e}"
        );
        clock.sleep(Duration::from_millis(50));
        assert!(!sim.is_finished());
    }

    /// The hints after a bootloader request on CAN: the UUID from the chip
    /// id, else the Katapult query; a lost reply is no error.
    #[test]
    fn bootloader_hints_on_can() {
        use kiseki_board::build_word::LinkCode;
        let can = Some(LinkCode::Can);
        let u = [0x75, 0x72, 0xa3, 0x17, 0x3e, 0xe8];
        let h = next_hints(Some(BootloaderKind::Katapult), can, &Chip::Uuid(u), None).join("\n");
        assert!(h.contains("--katapult-uuid 7572a3173ee8"), "{h}");
        let h = next_hints(Some(BootloaderKind::Katapult), can, &Chip::NoMessage, None).join("\n");
        assert!(
            h.contains("--katapult-uuid <UUID>")
                && h.contains("no chip-id message")
                && h.contains("-q"),
            "{h}"
        );
        let h = next_hints(None, can, &Chip::NoMessage, None).join("\n");
        assert!(h.contains("--katapult-uuid"), "{h}");
        let h = next_hints(None, Some(LinkCode::Usb), &Chip::NoUid, None).join("\n");
        assert!(
            h.contains("if it reset into Katapult") && h.contains("--port"),
            "{h}"
        );
        assert!(next_hints(None, None, &Chip::NoUid, None).is_empty());
        // A UART board: Katapult on the same port, flashed with ks-fw.
        let u = next_hints(
            Some(BootloaderKind::Katapult),
            Some(LinkCode::Uart),
            &Chip::NoUid,
            Some("/dev/ttyS1"),
        );
        assert!(
            u[0].contains("ks-fw flash") && u[0].contains("--port /dev/ttyS1"),
            "{u:?}"
        );
        assert!(!next_hints(None, Some(LinkCode::Uart), &Chip::NoUid, None).is_empty());
        assert!(
            next_hints(Some(BootloaderKind::RomUsb), None, &Chip::NoUid, None)[0]
                .contains("RPI-RP2")
        );
    }

    /// `led` against a simulated device that has a chain (and one that has
    /// none): frames reach the waveform path and read back as typed.
    #[test]
    fn led_command_drives_a_simulated_chain() {
        let clock = kiseki_time::World::new(5);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let sim = spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            SimConfig {
                neopixel: true,
                ..SimConfig::default()
            },
        );
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock.clone()));
        run(&mut c, &cmd(&["led", "info"]), "", None).unwrap();
        run(
            &mut c,
            &cmd(&["led", "ff0000", "00ff00", "0000ff"]),
            "",
            None,
        )
        .unwrap();
        clock.sleep(Duration::from_millis(5));
        assert_eq!(
            sim.outputs().leds.shown,
            [0xff, 0, 0, 0, 0xff, 0, 0, 0, 0xff]
        );
        // Repeats rotate the frame by one LED each time.
        run(
            &mut c,
            &cmd(&[
                "led", "ff0000", "00ff00", "0000ff", "--repeat", "3", "--every", "5",
            ]),
            "",
            None,
        )
        .unwrap();
        clock.sleep(Duration::from_millis(5));
        let o = sim.outputs().leds;
        assert_eq!(o.errors, 0);
        assert_eq!(o.frames.len(), 4);
        assert_eq!(o.frames[3].2, [0, 0, 0xff, 0xff, 0, 0, 0, 0xff, 0]);
        assert_eq!(c.led_info().unwrap().frames, 4);
        // Bad input: odd hex, empty, too long.
        for bad in [
            cmd(&["led", "abc"]),
            cmd(&["led", "zz"]),
            cmd(&["led", &"00".repeat(257)]),
        ] {
            assert!(run(&mut c, &bad, "", None).is_err(), "{bad:?}");
        }
        // No frame at all is a usage error of the parser.
        assert!(Cli::try_parse_from(["ks-device", "--sim", "led"]).is_err());
        assert_eq!(c.led_info().unwrap().frames, 4);
        drop(c);
        sim.stop().unwrap();

        // No chain: the command says so and sends nothing.
        let clock = kiseki_time::World::new(6);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let sim = spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            SimConfig::default(),
        );
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock));
        let e = run(&mut c, &cmd(&["led", "ff0000"]), "", None).unwrap_err();
        assert!(e.to_string().contains("drives 0 chains"), "{e}");
        run(&mut c, &cmd(&["led", "info"]), "", None).unwrap();
        drop(c);
        sim.stop().unwrap();
    }
}
