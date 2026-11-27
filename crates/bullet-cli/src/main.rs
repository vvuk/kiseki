// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bullet-cli` — talk to a Bullet device.
//!
//! ```text
//! bullet-cli [--serial PATH | --can IFNAME] [--schema-dir DIR] <command>
//!   identify                 identify + schema check
//!   clock                    estimate clock offset/rate
//!   stream                   stream a demo move on motor 0 and verify position
//!                            (enables motor 0 first)
//!   move <motor> <usteps> <s>  enable the motor, wait the settle time, move
//!                            <usteps> microsteps in <s> seconds (trapezoid)
//!   motor enable|disable <motor>   energise / release a motor's driver
//!   driver info <motor>      driver kind and bus address
//!   driver read <motor> <reg>        read a register (name or number)
//!   driver write <motor> <reg> <val> write a register, checked by IFCNT
//!   driver status <motor>    GSTAT and DRV_STATUS decoded
//!   driver setup <motor> --current A [--hold F] [--microsteps N]
//!         [--spreadcycle] [--no-interpolate] [--sense-ohm R | --board FILE]
//!                            configure a TMC2209 from physical units and
//!                            verify (sense resistor from the board file's
//!                            stepper in motor order, default the SKR Mini E3 V3.0)
//!   halt                     stop all motion (a latched fault stays latched)
//!   clear-fault              clear the latched fault and re-arm the device
//!   call <path> <json>       call an endpoint by name using the schema file
//!   board check <file>       load a board definition file and print a summary
//!   home-sim [ms-delay]      triggered stop on two simulated devices (motors on
//!                            one, endstop on the other, host-relayed stop), with
//!                            the given link delay in ms (default 1)
//! ```
//! Without `--serial` or `--can`, a simulated device is started in-process on
//! the in-memory CAN bus. `--serial` opens a USB CDC-ACM device (e.g.
//! `/dev/ttyACM0`) or the pty printed by `bullet-sim --pty`. `--can` needs the
//! `socketcan` feature and a running `bullet-sim --can IFNAME` (or a real
//! device).
#![forbid(unsafe_code)]

use bullet_host::Client;
use bullet_host::clock::ClockModel;
use bullet_host::motion::{Streamer, segment_from_poly};
use bullet_link::BlockingLink;
use bullet_proto::*;
use std::time::{Duration, Instant};

type Res = Result<(), Box<dyn std::error::Error>>;

fn run<L: BlockingLink>(c: &mut Client<L>, cmd: &[String], schema_dir: &str) -> Res
where
    L::Error: std::fmt::Debug,
{
    let info = c.identify()?;
    let caps = info.caps;
    match cmd.first().map(String::as_str) {
        Some("identify") | None => {
            println!("{info:#?}");
            println!(
                "schema hash {:016x}, board hash {:016x}, link {:?}, max message {} (client uses {})",
                info.schema_hash,
                info.board_hash,
                info.link,
                caps.max_message,
                c.max_message()
            );
        }
        Some("clock") => {
            let mut m = ClockModel::new(caps.tick_rate_hz);
            for _ in 0..50 {
                let t0 = Instant::now();
                let s = c.request::<GetClock>(&())?;
                m.add(t0, s.tick, Instant::now());
                std::thread::sleep(Duration::from_millis(5));
            }
            println!(
                "rate {:.1} Hz ({:+.2} ppm), max residual {:.0} ticks",
                m.rate,
                m.ppm(),
                m.max_residual()
            );
        }
        Some("stream") => {
            let mut m = ClockModel::new(caps.tick_rate_hz);
            for _ in 0..20 {
                let t0 = Instant::now();
                let s = c.request::<GetClock>(&())?;
                m.add(t0, s.tick, Instant::now());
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
            move_motor(c, &caps, motor, usteps, secs)?;
        }
        Some("motor") => {
            let on = match cmd.get(1).map(String::as_str) {
                Some("enable") => true,
                Some("disable") => false,
                _ => return Err("motor enable|disable <motor>".into()),
            };
            let motor: u8 = arg(cmd, 2, "motor enable|disable <motor>")?;
            println!("{:?}", c.enable_motor(motor, on)?);
        }
        Some("driver") => driver_cmd(c, cmd)?,
        Some("halt") => println!("{:?}", c.halt()?),
        Some("clear-fault") => match c.clear_fault()? {
            Some(f) => println!("cleared {f:?}"),
            None => println!("no fault was latched"),
        },
        Some("call") => {
            let path = cmd.get(1).ok_or("call <path> <json>")?;
            let args: serde_json::Value =
                serde_json::from_str(cmd.get(2).map_or("null", String::as_str))?;
            let schema =
                bullet_host::load_schema(std::path::Path::new(schema_dir), info.schema_hash)?;
            println!("{}", bullet_host::dynamic::call(c, &schema, path, &args)?);
        }
        Some(other) => return Err(format!("unknown command {other}").into()),
    }
    Ok(())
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
        std::thread::sleep(bullet_host::tmc2209::ENABLE_SETTLE);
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
) -> Res
where
    L::Error: std::fmt::Debug,
{
    use bullet_host::motion::decel_to_rest;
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
    let mut m = ClockModel::new(caps.tick_rate_hz);
    for _ in 0..20 {
        let t0 = Instant::now();
        let s = c.request::<GetClock>(&())?;
        m.add(t0, s.tick, Instant::now());
    }
    let p0 = c
        .request::<Position>(&GetPosition { motor })?
        .map_err(|e| format!("{e:?}"))?
        .position;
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

/// Register by name or number (`0x6c`, `108`).
fn parse_reg(s: &str) -> Result<u8, String> {
    use bullet_host::tmc2209::reg;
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
    let b = bullet_board::Board::load(file).map_err(|e| format!("{file}: {e}"))?;
    let st = b
        .resources
        .iter()
        .filter_map(|r| match &r.kind {
            bullet_board::model::ResourceKind::Stepper(s) => Some(s),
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
    use bullet_host::tmc2209::{self, Chopper, MotorBus, Settings};
    let sub = cmd.get(1).map(String::as_str).unwrap_or("");
    let motor: u8 = arg(cmd, 2, "driver info|read|write|status|setup <motor> ...")?;
    match sub {
        "info" => match c.driver_info(motor)? {
            Some(i) => println!("motor {motor}: {:?} at address {}", i.kind, i.address),
            None => println!("motor {motor}: no driver register bus"),
        },
        "read" => {
            let r = parse_reg(cmd.get(3).ok_or("driver read <motor> <reg>")?)?;
            let v = c.read_driver_reg(motor, r)?;
            println!("motor {motor} reg {r:#04x} = {v:#010x} ({v})");
        }
        "write" => {
            let r = parse_reg(cmd.get(3).ok_or("driver write <motor> <reg> <value>")?)?;
            let v = parse_u32(cmd.get(4).ok_or("driver write <motor> <reg> <value>")?)?;
            let n = tmc2209::write_checked(&mut MotorBus::new(c, motor)?, r, v)?;
            println!("motor {motor} reg {r:#04x} <- {v:#010x}, IFCNT now {n}");
        }
        "status" => {
            let st = tmc2209::status(&mut MotorBus::new(c, motor)?)?;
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
            match st.check() {
                Ok(()) => println!("status ok"),
                Err(e) => println!("{e}"),
            }
        }
        "setup" => {
            let mut current = None;
            let mut sense = None;
            let mut board = "boards/btt-skr-mini-e3-v3.0.board.kdl".to_string();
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
            let a = tmc2209::apply(&mut MotorBus::new(c, motor)?, &s)?;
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
        _ => return Err("driver info|read|write|status|setup <motor> ...".into()),
    }
    Ok(())
}

/// `board check <file>`: load, resolve and validate a board file.
fn board_check(file: &str) -> Res {
    match bullet_board::Board::load(file) {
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
    use bullet_host::motion::decel_to_rest;
    use bullet_host::relay::Hub;
    use bullet_host::trigger::{Device, MotorMove, TriggerSource, TriggeredMove, run};
    use bullet_sim::{InputSource, SimConfig};
    let mut hub = Hub::new();
    let mut sims = Vec::new();
    let mut devs = Vec::new();
    for drift in [75.0, -120.0] {
        let (h, d) = bullet_link::mem::link_pair(255);
        h.delay_handle().set(delay);
        d.delay_handle().set(delay);
        sims.push(bullet_sim::spawn(
            d,
            SimConfig {
                drift_ppm: drift,
                ..SimConfig::default()
            },
        ));
        let mut dev = Device::connect(Client::new(hub.attach(h)), 24)?;
        for m in 0..dev.info.caps.motors {
            dev.client.enable_motor(m, true)?;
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

fn main() -> Res {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("board") {
        return match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("check"), Some(f)) => board_check(f),
            _ => Err("usage: bullet-cli board check <file>".into()),
        };
    }
    if args.first().map(String::as_str) == Some("home-sim") {
        let ms: f64 = args.get(1).map_or(Ok(1.0), |a| a.parse())?;
        return home_sim(Duration::from_secs_f64(ms / 1e3));
    }
    let mut can = None;
    let mut serial = None;
    let mut schema_dir = "schema-out".to_string();
    let mut cmd = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--can" => can = it.next(),
            "--serial" => serial = Some(it.next().ok_or("--serial PATH")?),
            "--schema-dir" => schema_dir = it.next().ok_or("--schema-dir DIR")?,
            _ => cmd.push(a),
        }
    }
    if let Some(path) = serial {
        let link = bullet_link::serial::SerialLink::open(&path)?;
        return run(&mut Client::new(link), &cmd, &schema_dir);
    }
    match can {
        None => {
            let (h, d) = bullet_link::mem::can_pair();
            let sim = bullet_sim::spawn(
                bullet_link::canlink::CanLink::new(d, 0x101, 0x100),
                bullet_sim::SimConfig::default(),
            );
            let mut c = Client::new(bullet_link::canlink::CanLink::new(h, 0x100, 0x101));
            let r = run(&mut c, &cmd, &schema_dir);
            let s = sim.stop();
            r?;
            Ok(s?)
        }
        #[cfg(feature = "socketcan")]
        Some(ifname) => {
            let io = bullet_link::socketcan_io::SocketCanIo::open(&ifname)?;
            run(
                &mut Client::new(bullet_link::canlink::CanLink::new(io, 0x100, 0x101)),
                &cmd,
                &schema_dir,
            )
        }
        #[cfg(not(feature = "socketcan"))]
        Some(_) => Err("--can needs the socketcan feature".into()),
    }
}
