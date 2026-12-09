// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `kiseki-device` — talk to one Kiseki device (the device-level debug tool).
//!
//! ```text
//! kiseki-device [--serial PATH | --can IFNAME] [--schema-dir DIR] <command>
//!   identify                 identify + schema check, bootloader kind, reset
//!                            cause and watchdog state (kiseki/system/info)
//!   bootloader               reboot the device into its bootloader (Katapult,
//!                            the RP2040 ROM's USB drive (UF2);
//!                            USB, or CAN with `--can IF --id ID`) and print
//!                            the flashing command; refused while a
//!                            motor moves or for bootloaders without software
//!                            entry (SD card)
//!   clock                    estimate clock offset/rate
//!   stream                   stream a demo move on motor 0 and verify position
//!                            (enables motor 0 first)
//!   move <motor> <usteps> <s> [--poll-driver M]  enable the motor, wait the
//!                            settle time, move <usteps> microsteps in <s>
//!                            seconds (trapezoid); with --poll-driver, read
//!                            driver M's status back to back during the move
//!   motor enable|disable <motor>   energise / release a motor's driver
//!                            (the device releases every driver once it hears
//!                            nothing from a host for its host-loss timeout,
//!                            default 5 s: after the CLI exits, unless
//!                            `host-timeout off` was set first)
//!   host-timeout [off|<seconds>]   query or set the device's host-loss
//!                            timeout (1 s to 86400 s, or off = never release;
//!                            RAM only, a device reset restores 5 s)
//!   driver info <motor>      driver kind and bus address
//!   driver attach <motor> [tmc2209|tmc5160] [address]  a module in a socket
//!                            with its own line (Octopus, Manta; a TMC5160 on
//!                            the sockets' SPI bus, the line its chip select):
//!                            gated until `driver setup` (use --sense-ohm
//!                            there; RAM only)
//!   driver read <motor> <reg>        read a register (name or number)
//!   driver write <motor> <reg> <val> write a register, checked by IFCNT
//!   driver status <motor>    GSTAT and DRV_STATUS decoded; a driver reset
//!                            marks the motor unconfigured
//!   driver unconfigure <motor>   mark unconfigured (releases the motor)
//!   driver setup <motor> --current A [--hold F] [--microsteps N]
//!         [--spreadcycle] [--no-interpolate] [--sense-ohm R | --board FILE]
//!                            configure a TMC2209 from physical units, verify
//!                            and mark it configured (required before enable;
//!                            the motor must be released) (sense resistor from the board file's
//!                            stepper in motor order, default the SKR Mini E3 V3.0)
//!   halt                     stop all motion (a latched fault stays latched)
//!   led info | led <hex> [--repeat N] [--every MS]
//!                            addressable LED chain 0: report it, or send a
//!                            frame of raw bytes in wire order (repeats
//!                            rotate it by 3 bytes, every MS ms)
//!   pwm <index> <duty> [--hold SECS]
//!                            set PWM output <index> (board `pwm-output`
//!                            order) to a duty: 0..1, `N%` or `A/B` (e.g.
//!                            1/255); raw, no
//!                            printer config; keeps the session open SECS
//!                            seconds (default 0) before exiting. Touches no
//!                            heater and no motor
//!   clear-fault              clear the latched fault and re-arm the device
//!   bench stream [--profile a|b|c|d|all] [--seconds N] [--config FILE]
//!         [--gcode FILE] [--motor M]
//!                            measure the motion tick with motors streaming
//!                            (`bench.rs`); refused unless the device is a
//!                            bench image (firmware feature `bench-stream`).
//!                            `--sim-bench` instead of `--serial`/`--can`: a
//!                            simulated bench device in virtual time
//!   call <path> <json>       call an endpoint by name using the schema file
//!   board check <file>       load a board definition file and print a summary
//!   devices [--by-id-dir DIR] [--usb-details] [--can IFNAME]... [--reset [--force]] [--sim-bus N]
//!                            list Kiseki devices (the id to put in a printer
//!                            config): USB ones by their /dev/serial/by-id
//!                            name (--usb-details opens them); CAN ones by a
//!                            passive scan (changes nothing; id, board hash,
//!                            firmware compatibility, current node id);
//!                            --reset first resets every node id (refused
//!                            while another host is active unless --force)
//!   home-sim [ms-delay]      triggered stop on two simulated devices (motors on
//!                            one, endstop on the other, host-relayed stop), with
//!                            the given link delay in ms (default 1)
//!   home --sensor-serial PATH | --sensor-can IFNAME [--sensor-id ID]   --motor-serial PATH
//!         --motors 0[,1..] --distance USTEPS --speed USTEPS_PER_S
//!         [--input N] [--level high|low] [--accel USTEPS_PER_S2]
//!         [--keepalive-ms T] [--rt-priority P]
//!                            triggered move on real devices: the motors on the
//!                            motor device move up to USTEPS (sign = direction)
//!                            until input N on the sensor device reaches the
//!                            level; the host relays the stop. Same path for
//!                            both = trigger local to one device.
//!   sync-toggle --a-serial PATH | --a-can IFNAME [--a-id ID]  --b-serial PATH | --b-can IFNAME [--b-id ID]
//!         --pin-a N --pin-b M [--count K] [--period-ms T]
//!                            toggle pin N on device A and pin M on device B at
//!                            the same host instant (each device's clock model),
//!                            K times, T ms apart: the edge offset on a logic
//!                            analyser is the cross-device clock error, incl.
//!                            link-delay asymmetry (hardware-test-queue #34)
//! ```
//!
//! `--can IFNAME [--id ID]` brings the bus up as a host does (guard, reset
//! node ids, discovery; `--force-can-reset` overrides the guard) and talks
//! to the device with that id, or to the only device on the bus. Every
//! CAN-using command does the same (`home --sensor-can IF [--sensor-id ID]`,
//! `sync-toggle --a-can IF [--a-id ID]`). `--can-fixed-ids` (debug,
//! simulator only) skips discovery and uses the fixed node-0 pair
//! 0x100/0x101, e.g. against `kiseki-sim --can IF --tx-id 0x101 --rx-id
//! 0x100`; real firmware never answers there.
//!
//! Without `--serial` or `--can`, a simulated device is started in-process on
//! the in-memory CAN bus. `--serial` opens a USB CDC-ACM device (e.g.
//! `/dev/ttyACM0`) or the pty printed by `kiseki-sim --pty`. `--can` needs the
//! Linux (SocketCAN) and a running `kiseki-sim --can IFNAME` (or a real
//! device).
#![forbid(unsafe_code)]

mod bench;
mod can_open;
mod devices_cmd;

use kiseki_host::Client;
use kiseki_host::clock::ClockModel;
use kiseki_host::motion::{Streamer, segment_from_poly};
use kiseki_link::BlockingLink;
use kiseki_proto::*;
use std::time::Duration;

type Res = Result<(), Box<dyn std::error::Error>>;

fn run<L: BlockingLink>(c: &mut Client<L>, cmd: &[String], schema_dir: &str) -> Res
where
    L::Error: std::fmt::Debug,
{
    let info = c.identify()?;
    let caps = info.caps;
    match cmd.first().map(String::as_str) {
        Some("identify") | None => {
            if let Some(id) = c.identity() {
                println!("{}", devices_cmd::describe(id));
            }
            println!("{info:#?}");
            println!(
                "schema hash {:016x}, board hash {:016x}, link {:?}, max message {} (client uses {})",
                info.schema_hash,
                info.board_hash,
                info.link,
                caps.max_message,
                c.max_message()
            );
            if info.uid_hash != 0 {
                // The chip's Katapult CAN UUID (user decision 2026-12-02):
                // what `cargo build-fw ... --flash --katapult-uuid` takes.
                let u = kiseki_proto::identity::katapult_can_uuid(info.uid_hash);
                let hex = u.iter().map(|b| format!("{b:02x}")).collect::<String>();
                // Its first 4 hex digits: the chip suffix of an image built
                // with `id-suffix="chip"` (ksk-mxnz).
                // A chip id of all 0x00 or 0xFF bytes gives none: `-none`.
                let suffix = kiseki_proto::identity::chip_suffix(info.uid_hash)
                    .map_or("none (the chip id is all 0x00 or 0xFF)".into(), |s| {
                        String::from_utf8_lossy(&s).into_owned()
                    });
                println!("Katapult CAN UUID {hex} (chip suffix {suffix})");
            }
            match c.request::<SystemInfoEp>(&()) {
                Ok(s) => {
                    println!("{s:#?}");
                    if s.reset_cause.independent_watchdog {
                        println!(
                            "WARNING: the last reset was the hardware watchdog: the firmware hung or faulted"
                        );
                    }
                }
                Err(e) => println!("system info unavailable: {e}"),
            }
            // A fault raised while no host listened (for example a
            // `TickOverrun` trip) is sent with the next exchange: show it.
            // A link error here does not fail an identify that already
            // printed.
            if let Err(e) = c.pump(Duration::from_millis(50)) {
                println!("fault check: {e}");
            }
            for e in c.drain_events() {
                if let kiseki_host::Event::Fault(f) = e {
                    println!("fault reported: {f:?}");
                    if let Some(why) = kiseki_machine::lock_out_cause(&f) {
                        println!("locked out until reset: {why}");
                    }
                }
            }
        }
        Some("bootloader") => match c.request::<BootloaderEnterEp>(&BootloaderEnter {
            magic: BOOTLOADER_MAGIC,
        })? {
            Ok(ack) => {
                println!(
                    "device accepted: resetting into {:?} in {} ms; it leaves the link now",
                    ack.kind, ack.reboot_after_ms
                );
                if ack.kind == BootloaderKind::Katapult && info.link == LinkKind::Can {
                    // Katapult speaks its own CAN protocol and addresses nodes
                    // by its own UUID (docs/katapult-interface.md); its CAN
                    // bit rate is fixed when Katapult is built and must equal
                    // the bus rate (1 Mbit/s by default).
                    println!(
                        "next: wait ~1 s, then (Katapult's flashtool, same interface)\n  \
                         python3 flashtool.py -i <IFNAME> -q          # lists Katapult nodes and their UUIDs\n  \
                         python3 flashtool.py -i <IFNAME> -u <UUID> -f fw/kiseki.bin"
                    );
                } else if ack.kind == BootloaderKind::RomUsb {
                    // RP2040 ROM: BOOTSEL mode, a USB drive taking UF2.
                    println!(
                        "next: wait ~2 s for the RPI-RP2 USB drive (BOOTSEL mode, USB 2e8a:0003), then\n  \
                         (cd fw && KISEKI_I2C_BUS=LDC-I2C cargo build-rp) && cargo run -q -p kiseki-uf2 -- fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp kiseki-fw-rp.uf2\n  \
                         cp kiseki-fw-rp.uf2 /media/$USER/RPI-RP2/      # the drive reboots into the new image"
                    );
                } else if ack.kind == BootloaderKind::Katapult {
                    println!(
                        "next: wait ~2 s, find Katapult (USB 1d50:6177) in /dev/serial/by-id/, then\n  \
                         python3 flashtool.py -d /dev/serial/by-id/usb-katapult_<...>-if00 -f fw/kiseki.bin"
                    );
                }
            }
            Err(BootloaderError::NotSupported) => {
                return Err(
                    "refused: this image's bootloader cannot be entered from the application \
                     (e.g. sd-card: flash from the SD card at power on; see fw/README.md)"
                        .into(),
                );
            }
            Err(BootloaderError::MotorsMoving) => {
                return Err("refused: a motor stream is running or queued; `halt` first".into());
            }
            Err(BootloaderError::BadMagic) => {
                return Err(
                    "refused: bad magic (host and firmware disagree on the protocol)".into(),
                );
            }
        },
        Some("clock") => {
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
            println!(
                "rate {:.1} Hz ({:+.2} ppm), max residual {:.0} ticks (all samples), uncertainty {:.1} us",
                m.rate,
                m.ppm(),
                m.max_residual(),
                u.as_secs_f64() * 1e6
            );
        }
        Some("stream") => {
            let mut m = ClockModel::new(caps.tick_rate_hz, &c.clock().clone());
            for _ in 0..20 {
                let t0 = c.clock().now();
                let s = c.request::<GetClock>(&())?;
                m.add(t0, s.tick, c.clock().now());
            }
            let mut segs: Vec<WireSegment> = (0..200)
                .map(|i| segment_from_poly(0.25 * f64::from(i % 4), 0.0, 0.0, 50))
                .collect();
            segs.push(WireSegment {
                duration: 10,
                d1: 0,
                d2: 0,
                d3: 0,
            });
            enable_and_settle(c, 0)?;
            let pos = c
                .request::<Position>(&GetPosition { motor: 0 })?
                .map_err(|e| format!("{e:?}"))?
                .position;
            let mut st = Streamer::new(0, &caps, &m, 0, pos, m.tick_in(Duration::from_millis(30)));
            let r = st.run(c, &segs, 25)?;
            println!(
                "streamed {} segments, {} checks, final position {} (bit-exact)",
                r.sent, r.checks, r.final_report.position
            );
        }
        Some("move") => {
            let motor: u8 = arg(cmd, 1, "move <motor> <usteps> <seconds>")?;
            let usteps: f64 = arg(cmd, 2, "move <motor> <usteps> <seconds>")?;
            let secs: f64 = arg(cmd, 3, "move <motor> <usteps> <seconds>")?;
            let poll = match cmd.get(4).map(String::as_str) {
                Some("--poll-driver") => Some(arg::<u8>(cmd, 5, "--poll-driver <motor>")?),
                _ => None,
            };
            move_motor(c, &caps, motor, usteps, secs, poll)?;
        }
        Some("motor") => {
            let on = match cmd.get(1).map(String::as_str) {
                Some("enable") => true,
                Some("disable") => false,
                _ => return Err("motor enable|disable <motor>".into()),
            };
            let motor: u8 = arg(cmd, 2, "motor enable|disable <motor>")?;
            println!("{:?}", c.enable_motor(motor, on)?);
            if on {
                match c.host_timeout(None)? {
                    HostTimeout::Millis(ms) => println!(
                        "note: the device releases every driver {} s after the last host message (host-loss timeout); \
                         run `kiseki-device host-timeout off` first to keep the motor energised after this command exits",
                        f64::from(ms) / 1000.0
                    ),
                    HostTimeout::Off => println!(
                        "note: host-loss timeout is off: the motor stays energised until released or the device resets"
                    ),
                }
            }
        }
        Some("host-timeout") => {
            let set = match cmd.get(1).map(String::as_str) {
                None => None,
                Some("off") => Some(HostTimeout::Off),
                Some(v) => {
                    let secs: f64 = v
                        .parse()
                        .ok()
                        .filter(|s: &f64| s.is_finite() && *s >= 0.0)
                        .ok_or("usage: host-timeout [off|<seconds>]")?;
                    Some(HostTimeout::Millis(
                        (secs * 1000.0).round().min(f64::from(u32::MAX)) as u32,
                    ))
                }
            };
            match c.host_timeout(set)? {
                HostTimeout::Off => {
                    println!("host-loss timeout: off (drivers are never released on host loss)")
                }
                HostTimeout::Millis(ms) => println!(
                    "host-loss timeout: {} s (motion stops and every driver is released after that long without a host message)",
                    f64::from(ms) / 1000.0
                ),
            }
        }
        Some("driver") => driver_cmd(c, cmd)?,
        Some("bench") => {
            let o = bench::Opts::parse(&cmd[1..])?;
            bench::main(c, &caps, &o)?;
        }
        Some("halt") => println!("{:?}", c.halt()?),
        Some("pwm") => {
            let usage = "pwm <index> <duty: 0..1 | N% | A/B> [--hold SECS]";
            let output: u8 = arg(cmd, 1, usage)?;
            let duty = parse_pwm_duty(cmd.get(2).ok_or(usage)?).ok_or(usage)?;
            let hold: f64 = match cmd.get(3).map(String::as_str) {
                None => 0.0,
                Some("--hold") => arg(cmd, 4, usage)?,
                Some(_) => return Err(usage.into()),
            };
            let t = c.thermal_info()?;
            if output >= t.pwm_outputs {
                return Err(format!("the device has {} PWM outputs", t.pwm_outputs).into());
            }
            c.set_pwm(output, duty)?;
            // A topic is fire and forget: one round trip makes sure it
            // arrived before the session ends.
            c.thermal_info()?;
            println!(
                "PWM output {output}: duty {duty}/65535 ({:.3} %)",
                f64::from(duty) * 100.0 / 65_535.0
            );
            if hold > 0.0 {
                c.clock().sleep(Duration::from_secs_f64(hold));
            }
        }
        Some("led") => {
            let usage = "led info | led <hex bytes, wire order, e.g. 00ff00 ff0000> [--repeat N] [--every MS]";
            if cmd.get(1).map(String::as_str) == Some("info") {
                println!("{:?}", c.led_info()?);
            } else {
                let (mut frame, mut repeat, mut every) = (Vec::new(), 1u32, 20u64);
                let mut i = 1;
                while let Some(a) = cmd.get(i) {
                    match a.as_str() {
                        "--repeat" => {
                            repeat = arg(cmd, i + 1, usage)?;
                            i += 1;
                        }
                        "--every" => {
                            every = arg(cmd, i + 1, usage)?;
                            i += 1;
                        }
                        h => {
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
                    }
                    i += 1;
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
                println!(
                    "{repeat} frame(s) of {} bytes; device: frames {}, refused {}",
                    frame.len(),
                    after.frames,
                    after.refused
                );
            }
        }
        Some("clear-fault") => match c.clear_fault()? {
            Some(f) => println!("cleared {f:?}"),
            None => println!("no fault was latched"),
        },
        Some("call") => {
            let path = cmd.get(1).ok_or("call <path> <json>")?;
            let args: serde_json::Value =
                serde_json::from_str(cmd.get(2).map_or("null", String::as_str))?;
            // The schema this binary was built with needs no file (a
            // deployed host has no `schema-out/`, ksk-er11); a device on
            // another schema is resolved from the directory.
            let schema = if info.schema_hash == SCHEMA_HASH {
                kiseki_proto::schema_file::SchemaFile::current()
            } else {
                kiseki_host::load_schema(std::path::Path::new(schema_dir), info.schema_hash)?
            };
            println!("{}", kiseki_host::dynamic::call(c, &schema, path, &args)?);
        }
        Some(other) => return Err(format!("unknown command {other}").into()),
    }
    Ok(())
}

/// A PWM duty on the wire's scale from `0..1`, `N%` or `A/B` (rounded to
/// the nearest of 0..=65 535); `None` if malformed or outside 0..=1.
fn parse_pwm_duty(s: &str) -> Option<u16> {
    let f = if let Some(p) = s.strip_suffix('%') {
        p.trim().parse::<f64>().ok()? / 100.0
    } else if let Some((a, b)) = s.split_once('/') {
        let b: f64 = b.trim().parse().ok()?;
        if b == 0.0 {
            return None;
        }
        a.trim().parse::<f64>().ok()? / b
    } else {
        s.trim().parse().ok()?
    };
    (0.0..=1.0)
        .contains(&f)
        .then(|| (f * 65_535.0).round() as u16)
}

fn arg<T: std::str::FromStr>(cmd: &[String], i: usize, usage: &str) -> Result<T, String> {
    cmd.get(i)
        .and_then(|a| a.parse().ok())
        .ok_or_else(|| format!("usage: {usage}"))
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
    println!(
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
    println!(
        "motor {motor} moved; {ok} driver status reads of motor {poll} ok, {} failed",
        errors.len()
    );
    for e in &errors {
        println!("  {e}");
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err("driver bus errors during motion".into())
    }
}

/// Register by name or number (`0x6c`, `108`).
fn parse_reg(s: &str) -> Result<u8, String> {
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

fn parse_u32(s: &str) -> Result<u32, String> {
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

fn driver_cmd<L: BlockingLink>(c: &mut Client<L>, cmd: &[String]) -> Res
where
    L::Error: std::fmt::Debug,
{
    use kiseki_host::tmc2209::{self, Chopper, MotorBus, Settings};
    let sub = cmd.get(1).map(String::as_str).unwrap_or("");
    let motor: u8 = arg(
        cmd,
        2,
        "driver info|attach|read|write|status|setup <motor> ...",
    )?;
    // A TMC5160 (SPI) on this motor: write and status take its path.
    let spi = !matches!(sub, "attach" | "info")
        && c.driver_info(motor)?
            .is_some_and(|i| i.kind == kiseki_proto::DriverKind::Tmc5160);
    match sub {
        "attach" => {
            // A module in a socket with its own line (Octopus, Manta): a
            // TMC2209 on the line, or (`tmc5160`) a TMC5160 with the line
            // as its SPI chip select. Gated from now on until `driver
            // setup`.
            let (kind, rest) = match cmd.get(3).map(String::as_str) {
                Some("tmc5160") => (kiseki_proto::DriverKind::Tmc5160, 4),
                Some("tmc2209") => (kiseki_proto::DriverKind::Tmc2209, 4),
                _ => (kiseki_proto::DriverKind::Tmc2209, 3),
            };
            let address: u8 = match cmd.get(rest) {
                Some(a) => a.parse().map_err(|e| format!("address `{a}`: {e}"))?,
                None => 0,
            };
            c.attach_driver(motor, kind, address)?;
            println!(
                "motor {motor}: {kind:?} module attached at address {address} (unconfigured: run `driver setup {motor} ...`)"
            );
        }
        "info" => match c.driver_info(motor)? {
            Some(i) => println!("motor {motor}: {:?} at address {}", i.kind, i.address),
            None => println!("motor {motor}: no driver register bus"),
        },
        "read" => {
            let r = parse_reg(cmd.get(3).ok_or("driver read <motor> <reg>")?)?;
            let v = c.read_driver_reg(motor, r)?;
            println!("motor {motor} reg {r:#04x} = {v:#010x} ({v})");
        }
        "write" if spi => {
            // SPI: the device checks the mirrored value; no write counter.
            let r = parse_reg(cmd.get(3).ok_or("driver write <motor> <reg> <value>")?)?;
            let v = parse_u32(cmd.get(4).ok_or("driver write <motor> <reg> <value>")?)?;
            c.write_driver_reg(motor, r, v)?;
            println!("motor {motor} reg {r:#04x} <- {v:#010x} (mirrored back)");
        }
        "status" if spi => {
            let checked = kiseki_host::tmc5160::check_status(c, motor);
            match checked {
                Ok(st) => println!(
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
                Err(e) => println!("{e}"),
            }
        }
        "write" => {
            let r = parse_reg(cmd.get(3).ok_or("driver write <motor> <reg> <value>")?)?;
            let v = parse_u32(cmd.get(4).ok_or("driver write <motor> <reg> <value>")?)?;
            let n = tmc2209::write_checked(&mut MotorBus::new(c, motor)?, r, v)?;
            println!("motor {motor} reg {r:#04x} <- {v:#010x}, IFCNT now {n}");
        }
        "status" => {
            let st = tmc2209::status(&mut MotorBus::new(c, motor)?)?;
            let checked = tmc2209::check_status(c, motor);
            println!(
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
                Ok(_) => println!("status ok"),
                Err(e) => println!("{e}"),
            }
        }
        "setup" => {
            let mut current = None;
            let mut sense = None;
            let mut board = "configs/boards/btt-skr-mini-e3-v3.0.board.kdl".to_string();
            let mut s = Settings::new(0.0, 0.0);
            let mut it = cmd.iter().skip(3);
            while let Some(a) = it.next() {
                let mut val = |n: &str| {
                    it.next()
                        .cloned()
                        .ok_or_else(|| format!("{n} needs a value"))
                };
                match a.as_str() {
                    "--current" => current = Some(val("--current")?.parse::<f64>()?),
                    "--hold" => s.hold_fraction = val("--hold")?.parse()?,
                    "--microsteps" => s.microsteps = val("--microsteps")?.parse()?,
                    "--sense-ohm" => sense = Some(val("--sense-ohm")?.parse::<f64>()?),
                    "--board" => board = val("--board")?,
                    "--spreadcycle" => s.chopper = Chopper::SpreadCycle,
                    "--no-interpolate" => s.interpolate = false,
                    other => return Err(format!("driver setup: unknown option {other}").into()),
                }
            }
            s.run_current = current.ok_or("driver setup needs --current <A rms>")?;
            s.sense_ohm = match sense {
                Some(r) => r,
                None => board_sense(&board, motor)?,
            };
            if spi {
                let a = kiseki_host::tmc5160::setup(c, motor, &s)?;
                println!(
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
            println!(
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
        "unconfigure" => {
            c.set_driver_configured(motor, false)?;
            println!("motor {motor}: marked unconfigured (and released)");
        }
        _ => {
            return Err(
                "driver info|attach|read|write|status|setup|unconfigure <motor> ...".into(),
            );
        }
    }
    Ok(())
}

/// `board check <file>`: load, resolve and validate a board file.
fn board_check(file: &str) -> Res {
    match kiseki_board::Board::load(file) {
        Ok(b) => {
            println!(
                "{}: {} ({} {})",
                b.id, b.info.name, b.info.vendor, b.info.revision
            );
            println!("  hash      {:016x}", b.hash());
            let m = &b.mcu;
            let hse = m
                .hse_hz
                .map_or("internal".to_string(), |h| format!("HSE {h} Hz"));
            println!(
                "  mcu       {}, {} KiB flash, app at +{:#x}, {hse}",
                m.chip,
                m.flash_kib,
                m.app_offset()
            );
            let links: Vec<&str> = b.links.iter().map(|l| l.name.as_str()).collect();
            println!("  links     {} (default {})", links.join(", "), links[0]);
            let buses: Vec<&str> = b.buses.iter().map(|x| x.name.as_str()).collect();
            println!("  buses     {}", buses.join(", "));
            for r in &b.resources {
                let pin = r.kind.pin().map_or(String::new(), |p| format!(" {p}"));
                println!("  {:<13} {}{pin}", r.kind.node_type(), r.name);
            }
            println!("  jumpers   {}, shared {}", b.jumpers.len(), b.shared.len());
            for p in &b.eddy_probes {
                println!(
                    "  eddy-probe    {} on {}: {}",
                    p.name,
                    p.bus,
                    p.children.join("; ")
                );
            }
            // The board's eddy-probe values, read by the printer config's
            // parser (kiseki-board checks only their names).
            let probe_errs = kiseki_config::eddy_probe::check_board_probes(&b);
            if !probe_errs.is_empty() {
                let n = probe_errs.len();
                eprintln!("{}", kiseki_board::Error(probe_errs));
                return Err(format!("{n} error(s) in {file}").into());
            }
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
                println!(
                    "  link {}: device base build hash (board and link) {:016x}, inputs {}: {}",
                    l.name,
                    d.build_hash(),
                    t.len(),
                    t.join(", ")
                );
            }
            Ok(())
        }
        Err(e) => {
            eprintln!("{e}");
            Err(format!("{} error(s) in {file}", e.0.len()).into())
        }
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
    println!("{rep:#?}");
    if let Some(l) = rep.stop_latency() {
        println!("stop latency {:.3} ms", l * 1e3);
    }
    let one = f64::from(1u32 << 20) * f64::from(1u32 << 20) * f64::from(1u32 << 15);
    for m in &rep.motors {
        println!(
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
    sensor_id: Option<String>,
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

fn parse_home(args: &[String]) -> Result<HomeOpts, String> {
    let mut o = HomeOpts {
        level: true,
        ..HomeOpts::default()
    };
    let mut it = args.iter();
    let val = |it: &mut std::slice::Iter<'_, String>, n: &str| -> Result<String, String> {
        it.next()
            .cloned()
            .ok_or_else(|| format!("{n} needs a value"))
    };
    let num = |s: String, n: &str| -> Result<f64, String> {
        s.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{n}: bad number {s}"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sensor-serial" => o.sensor_serial = Some(val(&mut it, a)?),
            "--sensor-can" => o.sensor_can = Some(val(&mut it, a)?),
            "--sensor-id" => o.sensor_id = Some(val(&mut it, a)?),
            "--force-can-reset" => o.can.force = true,
            "--can-fixed-ids" => o.can.fixed = true,
            "--bitrate" => {
                o.can.bitrate = Some(
                    val(&mut it, a)?
                        .parse()
                        .map_err(|_| "--bitrate: bit/s".to_string())?,
                )
            }
            "--motor-serial" => o.motor_serial = Some(val(&mut it, a)?),
            "--motors" => {
                o.motors = val(&mut it, a)?
                    .split(',')
                    .map(|m| {
                        m.trim()
                            .parse()
                            .map_err(|_| format!("--motors: bad index {m}"))
                    })
                    .collect::<Result<_, _>>()?
            }
            "--distance" => o.distance = num(val(&mut it, a)?, a)?,
            "--speed" => o.speed = num(val(&mut it, a)?, a)?,
            "--accel" => o.accel = Some(num(val(&mut it, a)?, a)?),
            "--input" => {
                o.input = val(&mut it, a)?
                    .parse()
                    .map_err(|_| "--input: bad index".to_string())?
            }
            "--level" => {
                o.level = match val(&mut it, a)?.as_str() {
                    "high" | "1" => true,
                    "low" | "0" => false,
                    l => return Err(format!("--level: {l} (high|low)")),
                }
            }
            "--keepalive-ms" => {
                o.keepalive = Some(Duration::from_secs_f64(num(val(&mut it, a)?, a)? / 1e3))
            }
            "--rt-priority" => {
                o.rt_priority = Some(
                    val(&mut it, a)?
                        .parse()
                        .map_err(|_| "--rt-priority: 1..=99".to_string())?,
                )
            }
            other => return Err(format!("home: unknown option {other}")),
        }
    }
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
            println!("note: {n}: real-time scheduling refused ({e}); running normally");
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
    println!("{rep:#?}");
    if let Some(l) = rep.stop_latency() {
        println!("stop latency {:.3} ms", l * 1e3);
    }
    for r in hub.relay_log() {
        if let Some(s) = r.sent() {
            println!(
                "host relay: Triggered read -> stop written {:.3} ms",
                s.duration_since(r.received).as_secs_f64() * 1e3
            );
        }
    }
    let one = f64::from(1u32 << 20) * f64::from(1u32 << 20) * f64::from(1u32 << 15);
    for m in &rep.motors {
        println!(
            "motor {}/{}: at trigger {:.3} usteps, final {:.3}, overshoot {:.3}",
            m.device,
            m.motor,
            m.at_trigger.map_or(f64::NAN, |p| p as f64 / one),
            m.final_position as f64 / one,
            m.overshoot.map_or(f64::NAN, |p| p as f64 / one)
        );
    }
    println!(
        "motors left enabled (kiseki-device --serial {motor_path} motor disable N to release)"
    );
    Ok(())
}

/// Attach `--X-serial PATH` or `--X-can IFNAME [--X-id ID]` (from `args`)
/// to `hub`; CAN devices are found by discovery (`can_open`).
fn attach_named(
    hub: &mut kiseki_host::relay::Hub,
    #[cfg(target_os = "linux")] buses: &mut can_open::CanBuses,
    args: &[String],
    x: &str,
) -> Result<kiseki_host::relay::HubLink, Box<dyn std::error::Error>> {
    let get = |k: String| {
        args.iter()
            .position(|a| *a == k)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    if let Some(p) = get(format!("--{x}-serial")) {
        return Ok(hub.attach(kiseki_link::serial::SerialLink::open(&p)?)?);
    }
    #[cfg(target_os = "linux")]
    if let Some(i) = get(format!("--{x}-can")) {
        let id = get(format!("--{x}-id"));
        let link = buses.open(&i, id.as_deref(), can_open::CanFlags::from_args(args))?;
        return Ok(hub.attach(link)?);
    }
    Err(format!("need --{x}-serial PATH or --{x}-can IFNAME [--{x}-id ID] (CAN on Linux)").into())
}

/// `sync-toggle`: see the usage.
fn sync_toggle(args: &[String]) -> Res {
    use kiseki_host::relay::Hub;
    use kiseki_host::trigger::Device;
    let num = |k: &str, d: Option<u64>| -> Result<u64, String> {
        match args
            .iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
        {
            Some(v) => v.parse().map_err(|_| format!("{k}: bad number {v}")),
            None => d.ok_or_else(|| format!("sync-toggle: need {k}")),
        }
    };
    let pins = [
        u8::try_from(num("--pin-a", None)?)?,
        u8::try_from(num("--pin-b", None)?)?,
    ];
    let count = num("--count", Some(20))?;
    let period = Duration::from_millis(num("--period-ms", Some(200))?);
    let mut hub = Hub::new();
    #[cfg(target_os = "linux")]
    let mut buses = can_open::CanBuses::default();
    let la = attach_named(
        &mut hub,
        #[cfg(target_os = "linux")]
        &mut buses,
        args,
        "a",
    )?;
    let lb = attach_named(
        &mut hub,
        #[cfg(target_os = "linux")]
        &mut buses,
        args,
        "b",
    )?;
    let mut devs = [
        Device::connect(Client::new(la), 24)?,
        Device::connect(Client::new(lb), 24)?,
    ];
    println!(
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
        println!("{k}, {:.1}, {:.1}", u[0], u[1]);
        clk.sleep(period);
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match real_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

const HELP: &str = "\
kiseki-device: talk to one Kiseki device (the device-level debug tool)

USAGE:
  kiseki-device [OPTIONS] [COMMAND]

With no --serial or --can, a simulated device is started in-process.

OPTIONS:
  --serial PATH        USB CDC-ACM device (e.g. /dev/ttyACM0) or a kiseki-sim pty
  --can IFNAME         SocketCAN interface (Linux); brings the bus up as a host does
  --id ID              with --can: the device id (default: the only device on the bus)
  --force-can-reset    override the guard against resetting node ids
  --can-fixed-ids      debug, simulator only: fixed node-0 pair 0x100/0x101
  --bitrate N          CAN bit rate
  --schema-dir DIR     schema files for `call` (default schema-out)
  --sim-bench          simulated bench device in virtual time (for `bench`)
  -h, --help           print this help

COMMANDS (default: identify):
  identify                    identity, schema check, bootloader kind, reset cause
  bootloader                  reboot into the bootloader and print the flash command
  clock                       estimate clock offset and rate
  stream                      stream a demo move on motor 0 and verify position
  move <motor> <usteps> <s> [--poll-driver M]
                              enable the motor and move <usteps> microsteps in <s> seconds
  motor enable|disable <motor>
  host-timeout [off|<seconds>]  query or set the host-loss timeout
  driver info|read|write|status|unconfigure|attach|setup <motor> ...
      info <motor>                    driver kind and bus address
      attach <motor> [kind] [address] module in a socket (tmc2209, default, or tmc5160)
      read <motor> <reg>              read a register (name or number)
      write <motor> <reg> <val>       write a register, checked by IFCNT (TMC5160: mirrored)
      status <motor>                  GSTAT and DRV_STATUS decoded
      unconfigure <motor>             mark unconfigured (releases the motor)
      setup <motor> --current A [--hold F] [--microsteps N] [--spreadcycle]
            [--no-interpolate] [--sense-ohm R | --board FILE]
  halt                        stop all motion
  clear-fault                 clear the latched fault and re-arm the device
  led info | led <hex> [--repeat N] [--every MS]
  pwm <index> <duty: 0..1 | N% | A/B> [--hold SECS]
  bench stream [--profile a|b|c|d|all] [--seconds N] [--config FILE]
            [--gcode FILE] [--motor M]
  call <path> <json>          call an endpoint by name using the schema file

COMMANDS THAT TAKE THEIR OWN OPTIONS (no --serial/--can):
  board check <file>          load a board definition file and print a summary
  devices [--by-id-dir DIR] [--usb-details] [--can IFNAME]... [--reset [--force]] [--sim-bus N]
                              list Kiseki devices
  home-sim [ms-delay]         triggered stop on two simulated devices
  home --sensor-serial PATH | --sensor-can IFNAME [--sensor-id ID]
       --motor-serial PATH --motors 0[,1..] --distance USTEPS --speed USTEPS_PER_S
       [--input N] [--level high|low] [--accel USTEPS_PER_S2]
       [--keepalive-ms T] [--rt-priority P]
                              triggered move on real devices
  sync-toggle --a-serial PATH | --a-can IFNAME [--a-id ID]
       --b-serial PATH | --b-can IFNAME [--b-id ID]
       --pin-a N --pin-b M [--count K] [--period-ms T]
                              toggle a pin on each of two devices at the same host instant
";

fn real_main() -> Res {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
        && args.first().is_none_or(|a| a != "call")
    {
        print!("{HELP}");
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("devices") {
        return devices_cmd::main(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("board") {
        return match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("check"), Some(f)) => board_check(f),
            _ => Err("usage: kiseki-device board check <file>".into()),
        };
    }
    if args.first().map(String::as_str) == Some("sync-toggle") {
        return sync_toggle(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("home") {
        return home(&parse_home(&args[1..])?);
    }
    if args.first().map(String::as_str) == Some("home-sim") {
        let ms: f64 = args.get(1).map_or(Ok(1.0), |a| a.parse())?;
        return home_sim(Duration::from_secs_f64(ms / 1e3));
    }
    let mut can = None;
    let mut can_id: Option<String> = None;
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let can_flags = can_open::CanFlags::from_args(&args);
    let mut serial = None;
    let mut sim_bench = false;
    let mut schema_dir = "schema-out".to_string();
    let mut cmd = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--can" => can = it.next(),
            "--id" => can_id = Some(it.next().ok_or("--id DEVICE-ID")?),
            "--force-can-reset" | "--can-fixed-ids" => {}
            "--bitrate" => {
                it.next().ok_or("--bitrate N")?;
            }
            "--serial" => serial = Some(it.next().ok_or("--serial PATH")?),
            "--sim-bench" => sim_bench = true,
            "--schema-dir" => schema_dir = it.next().ok_or("--schema-dir DIR")?,
            _ => cmd.push(a),
        }
    }
    if can_id.is_some() && can.is_none() {
        return Err("--id needs --can IFNAME".into());
    }
    if sim_bench {
        // A simulated bench image (four motors) in virtual time.
        use kiseki_link::canlink::CanLink;
        let clock = kiseki_time::World::new(1);
        let (h, d) = kiseki_link::vlink::can_pair(&clock, 5);
        let sim = kiseki_sim::spawn_virtual(
            CanLink::with_clock(d, 0x101, 0x100, clock.clone()),
            kiseki_sim::SimConfig {
                bench: true,
                // A chain, so `led` and `bench stream --leds` can be tried.
                neopixel: true,
                resources: kiseki_sim::SimResources {
                    motors: (0..4).map(|m| Some((0, m))).collect(),
                    ..kiseki_sim::SimResources::default()
                },
                ..kiseki_sim::SimConfig::default()
            },
        );
        let mut c = Client::new(CanLink::with_clock(h, 0x100, 0x101, clock));
        let r = run(&mut c, &cmd, &schema_dir);
        drop(c);
        let s = sim.stop();
        r?;
        return Ok(s?);
    }
    if let Some(path) = serial {
        let link = kiseki_link::serial::SerialLink::open(&path)?;
        return run(&mut Client::new(link), &cmd, &schema_dir);
    }
    match can {
        None => {
            let (h, d) = kiseki_link::mem::can_pair();
            let sim = kiseki_sim::spawn(
                kiseki_link::canlink::CanLink::new(d, 0x101, 0x100),
                kiseki_sim::SimConfig {
                    // A chain, so `led` can be tried.
                    neopixel: true,
                    ..kiseki_sim::SimConfig::default()
                },
            );
            let mut c = Client::new(kiseki_link::canlink::CanLink::new(h, 0x100, 0x101));
            let r = run(&mut c, &cmd, &schema_dir);
            let s = sim.stop();
            r?;
            Ok(s?)
        }
        #[cfg(target_os = "linux")]
        Some(ifname) => {
            // Bring the bus up and talk to the device with this id (or the
            // only one); `--can-fixed-ids`: the fixed node-0 pair (debug).
            let link = can_open::CanBuses::default().open(&ifname, can_id.as_deref(), can_flags)?;
            run(&mut Client::new(link), &cmd, &schema_dir)
        }
        #[cfg(not(target_os = "linux"))]
        Some(_) => Err("--can needs SocketCAN (Linux only)".into()),
    }
}

#[cfg(test)]
mod pwm_duty_tests {
    use super::parse_pwm_duty;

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
    use kiseki_link::canlink::CanLink;
    use kiseki_sim::{SimConfig, spawn_virtual};

    fn cmd(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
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
        )
        .unwrap();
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
        run(&mut c, &cmd(&["led", "info"]), "").unwrap();
        run(&mut c, &cmd(&["led", "ff0000", "00ff00", "0000ff"]), "").unwrap();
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
            cmd(&["led"]),
            cmd(&["led", &"00".repeat(257)]),
        ] {
            assert!(run(&mut c, &bad, "").is_err(), "{bad:?}");
        }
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
        let e = run(&mut c, &cmd(&["led", "ff0000"]), "").unwrap_err();
        assert!(e.to_string().contains("drives 0 chains"), "{e}");
        run(&mut c, &cmd(&["led", "info"]), "").unwrap();
        drop(c);
        sim.stop().unwrap();
    }
}
