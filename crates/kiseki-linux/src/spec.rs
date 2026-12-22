// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a process device is, as the daemon hands it over: command-line
//! arguments, so `ps` shows it and a person can start one by hand.

use kiseki_proto::{AccelKind, DeviceId};
use std::ffi::OsString;
use std::path::PathBuf;

/// The accelerometer of a process device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccelSpec {
    /// The chip.
    pub kind: AccelKind,
    /// Its spidev node (`/dev/spidev1.0`).
    pub spidev: PathBuf,
}

/// A process device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// Its name in the printer config, for messages and the id it reports.
    pub name: String,
    /// The build hash it reports at identify: the config's, since nothing
    /// is built for it.
    pub build_hash: u64,
    /// The accelerometer it reads.
    pub accel: Option<AccelSpec>,
    /// Real-time priority (`SCHED_FIFO`) its threads ask for: that of the
    /// daemon's link threads, so that a load they get through does not
    /// silence the device. `None`, or without the privilege: normal.
    pub rt_priority: Option<u8>,
}

/// The arguments of [`Spec`].
#[derive(clap::Args, Debug, Clone)]
pub(crate) struct SpecArgs {
    /// The device's name in the printer config.
    #[arg(long)]
    name: String,
    /// The build hash to report (hex).
    #[arg(long, value_name = "HEX", value_parser = |s: &str| u64::from_str_radix(s, 16))]
    build_hash: u64,
    /// The accelerometer's chip, as a board file names it (`lis2dw12`).
    #[arg(long, value_name = "KIND", requires = "spidev", value_parser = kind)]
    accel: Option<AccelKind>,
    /// The accelerometer's spidev node.
    #[arg(long, value_name = "PATH", requires = "accel")]
    spidev: Option<PathBuf>,
    /// Real-time priority to ask for.
    #[arg(long, value_name = "PRIORITY")]
    rt_priority: Option<u8>,
}

fn kind(s: &str) -> Result<AccelKind, String> {
    AccelKind::from_board_kind(s).ok_or_else(|| format!("no accelerometer chip `{s}`"))
}

impl From<SpecArgs> for Spec {
    fn from(a: SpecArgs) -> Self {
        Self {
            name: a.name,
            build_hash: a.build_hash,
            accel: a
                .accel
                .zip(a.spidev)
                .map(|(kind, spidev)| AccelSpec { kind, spidev }),
            rt_priority: a.rt_priority,
        }
    }
}

impl Spec {
    /// The arguments that parse back to this ([`SpecArgs`]).
    pub fn args(&self) -> Vec<OsString> {
        // `--x=value`: a value that starts with a dash stays a value.
        let mut v: Vec<OsString> = vec![
            format!("--name={}", self.name).into(),
            format!("--build-hash={:016x}", self.build_hash).into(),
        ];
        if let Some(a) = &self.accel {
            v.push(format!("--accel={}", a.kind.board_kind()).into());
            let mut p = OsString::from("--spidev=");
            p.push(&a.spidev);
            v.push(p);
        }
        if let Some(p) = self.rt_priority {
            v.push(format!("--rt-priority={p}").into());
        }
        v
    }

    /// The device id it reports: its name in the id alphabet (`a-z`, `0-9`,
    /// `-`, at most 20), `linux` when nothing of it is left.
    pub fn device_id(&self) -> DeviceId {
        let id: String = self
            .name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(20)
            .collect();
        kiseki_proto::identity::parse_device_id(id.trim_matches('-'))
            .or_else(|_| kiseki_proto::identity::parse_device_id("linux"))
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        spec: SpecArgs,
    }

    #[test]
    fn the_arguments_parse_back() {
        for accel in [
            None,
            Some(AccelSpec {
                kind: AccelKind::Lis2dw12,
                spidev: "/dev/spidev1.0".into(),
            }),
        ] {
            for name in ["bed", "-odd name"] {
                let s = Spec {
                    name: name.into(),
                    build_hash: 0x00ab_cdef_0123_4567,
                    accel: accel.clone(),
                    rt_priority: accel.as_ref().map(|_| 10),
                };
                let args = std::iter::once(OsString::from("x")).chain(s.args());
                assert_eq!(Spec::from(Cli::try_parse_from(args).unwrap().spec), s);
            }
        }
    }

    #[test]
    fn half_an_accelerometer_is_refused() {
        let p = |a: &[&str]| {
            Cli::try_parse_from(["x", "--name=a", "--build-hash=1"].iter().chain(a)).is_ok()
        };
        assert!(p(&[]));
        assert!(p(&["--accel=lis2dw12", "--spidev=/dev/spidev0.0"]));
        assert!(!p(&["--accel=lis2dw12"]));
        assert!(!p(&["--spidev=/dev/spidev0.0"]));
        assert!(!p(&["--accel=mpu9250", "--spidev=/dev/spidev0.0"]));
    }

    #[test]
    fn the_id_is_the_name_in_the_id_alphabet() {
        let id = |name: &str| {
            Spec {
                name: name.into(),
                build_hash: 0,
                accel: None,
                rt_priority: None,
            }
            .device_id()
            .as_str()
            .to_string()
        };
        assert_eq!(id("bed"), "bed");
        assert_eq!(id("Bed Host"), "bed-host");
        assert_eq!(id("a-very-long-device-name-here"), "a-very-long-device-n");
        assert_eq!(id("ß"), "linux");
    }
}
