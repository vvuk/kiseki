// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The device as a process: started by the daemon ([`start`]), run on its
//! standard input ([`run_process`]).

#[cfg(target_os = "linux")]
use crate::AccelSpec;
use crate::Spec;
use crate::spec::SpecArgs;
use kiseki_link::serial::SerialLink;
use kiseki_time::Clock;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;

/// The first argument that makes a program the device ([`run_from_args`]).
const SUBCOMMAND: &str = "linux-device";

#[derive(clap::Parser)]
struct Cli {
    #[command(flatten)]
    spec: SpecArgs,
}

/// For the start of a program's `main`: be the process device when `args`
/// (without the program's name) are those of [`start`], until the daemon
/// ends it. `None` when they are not.
pub fn run_from_args(args: &[String]) -> Option<Result<(), String>> {
    let (first, _) = args.split_first()?;
    if first != SUBCOMMAND {
        return None;
    }
    // The subcommand stands where clap expects the program's name.
    Some(
        <Cli as clap::Parser>::try_parse_from(args)
            .map_err(|e| e.to_string())
            .and_then(|c| run_process(&c.spec.into())),
    )
}

/// Start `program`, whose `main` calls [`run_from_args`], as the process device `spec` and return the link to it.
///
/// The process gets one end of a socket pair as its standard input and
/// ends when the link is dropped. Its errors go to this program's standard
/// error. A sensor node it could not open is refused here, with the cause,
/// rather than as a device that does not answer.
pub fn start(program: &Path, spec: &Spec, clock: &Clock) -> Result<SerialLink, String> {
    #[cfg(target_os = "linux")]
    if let Some(a) = &spec.accel {
        open_sensor(a)?;
    }
    let io = |e: std::io::Error| format!("cannot start the device process: {e}");
    let (host, device) = UnixStream::pair().map_err(io)?;
    let mut child = {
        use std::os::unix::process::CommandExt;
        Command::new(program)
            // `program` may be `/proc/self/exe`: a name for `ps`.
            .arg0("ks-printer")
            .arg(SUBCOMMAND)
            .args(spec.args())
            .stdin(Stdio::from(OwnedFd::from(device)))
            .stdout(Stdio::null())
            // Ctrl-C in a terminal is for the daemon, which ends the
            // device by closing the link.
            .process_group(0)
            .spawn()
            .map_err(io)?
    };
    let link = SerialLink::from_socket(host).map_err(|e| e.to_string())?;
    let name = spec.name.clone();
    // Collects the exit status, so that no zombie stays.
    clock
        .spawn_daemon(format!("reap-{name}"), move || match child.wait() {
            Ok(s) if s.success() => {}
            Ok(s) => eprintln!("device `{name}`: its process ended: {s}"),
            Err(e) => eprintln!("device `{name}`: waiting for its process: {e}"),
        })
        .map_err(io)?;
    Ok(link)
}

/// Be the device `spec` on standard input (a stream socket, [`start`])
/// until its other end closes.
fn run_process(spec: &Spec) -> Result<(), String> {
    // A service manager signals the whole service: the daemon answers it
    // and shuts the machine down, for which it needs this device. The flag
    // is never read: taking the signal is what keeps it from ending us.
    for sig in [
        signal_hook::consts::SIGTERM,
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGHUP,
        signal_hook::consts::SIGUSR1,
    ] {
        signal_hook::flag::register(sig, Arc::default())
            .map_err(|e| format!("signal {sig}: {e}"))?;
    }
    use std::os::fd::AsFd;
    let fd = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|e| format!("standard input: {e}"))?;
    let socket = UnixStream::from(fd);
    socket.local_addr().map_err(|e| {
        format!("standard input is not a socket ({e}): ks-printer starts this command itself")
    })?;
    let link = SerialLink::from_socket(socket).map_err(|e| e.to_string())?;
    serve_on(link, spec)
}

/// The sensor's node, set up for its chip; the error says what to do.
#[cfg(target_os = "linux")]
fn open_sensor(a: &AccelSpec) -> Result<crate::spidev_bus::SpidevDevice, String> {
    use crate::spidev_bus::SpidevDevice;
    use kiseki_fw_support::{adxl345::Adxl345, lis2dw12::Lis2dw12};
    use kiseki_proto::AccelKind;
    match a.kind {
        AccelKind::Adxl345 => SpidevDevice::open::<Adxl345>(&a.spidev),
        AccelKind::Lis2dw12 => SpidevDevice::open::<Lis2dw12>(&a.spidev),
    }
    .map_err(|e| {
        let p = a.spidev.display();
        match e.kind() {
            std::io::ErrorKind::NotFound => format!(
                "{p} does not exist: turn on the host's SPI bus with its spidev driver (a device-tree overlay on most boards)"
            ),
            std::io::ErrorKind::PermissionDenied => format!(
                "{p}: permission denied: the user ks-printer runs as needs read and write access (a udev rule, or the group that owns the node)"
            ),
            _ => format!("{p}: {e}"),
        }
    })
}

#[cfg(target_os = "linux")]
fn serve_on(link: SerialLink, spec: &Spec) -> Result<(), String> {
    let spi = spec.accel.as_ref().map(open_sensor).transpose()?;
    if let Some(p) = spec.rt_priority {
        // The accelerometer's thread inherits it. Refused: the daemon says
        // so of its own threads.
        use thread_priority::*;
        if let Ok(p) = ThreadPriorityValue::try_from(p) {
            let _ = set_thread_priority_and_policy(
                thread_native_id(),
                ThreadPriority::Crossplatform(p),
                ThreadSchedulePolicy::Realtime(RealtimeThreadSchedulePolicy::Fifo),
            );
        }
    }
    crate::serve(link, spec, spi, &Clock::real())
}

#[cfg(not(target_os = "linux"))]
fn serve_on(_link: SerialLink, _spec: &Spec) -> Result<(), String> {
    Err("a process device reads the host's buses through Linux's spidev".into())
}
