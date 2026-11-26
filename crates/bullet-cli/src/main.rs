// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bullet-cli` — talk to a Bullet device.
//!
//! ```text
//! bullet-cli [--serial PATH | --can IFNAME] [--schema-dir DIR] <command>
//!   identify                 identify + schema check
//!   clock                    estimate clock offset/rate
//!   stream                   stream a demo move and verify position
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
        devs.push(Device::connect(Client::new(hub.attach(h)), 24)?);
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
