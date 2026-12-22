// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `setup.firmware.status` through the daemon API on the simulator, in
//! virtual time: no config, a config whose simulated device matches, a
//! simulated device that runs another build (the bring-up refuses it), a
//! config changed on disk since the session came up, a saved image of a
//! release package.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kiseki_api::setup::{ConfigKind, SetupCall};
use kiseki_api::setup_firmware::FirmwareStatus;
use kiseki_api::{Call, StateDoc, Summary};
use kiseki_machine::MachineOptions;
use kiseki_machine::sim::SimOptions;
use kiseki_printer::setup::{Setup, SetupOptions};
use kiseki_printer::setup_firmware::{FwHost, SAVED_DIR, stem};
use kiseki_printer::{Daemon, DaemonOptions, LinkSource, LocalClient};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static DIRS: AtomicU32 = AtomicU32::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn temp_dir(what: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "kiseki-setup-fw-{what}-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture() -> String {
    std::fs::read_to_string(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .unwrap()
}

struct Rig {
    daemon: Option<Daemon>,
    dir: PathBuf,
}

impl Rig {
    /// A `--sim` daemon on `dir/printer.kdl` holding `text` (`None`: no
    /// file); `mismatch`: the simulated devices that run another build;
    /// `package`: the release package the daemon runs from.
    fn new(seed: u64, text: Option<&str>, mismatch: &[&str], package: Option<PathBuf>) -> Rig {
        let clock = kiseki_time::World::new(seed);
        let (source, _sim) = sim_source(&clock, seed, mismatch);
        Rig::spawn(&clock, text, source, package, MachineOptions::default())
    }

    /// [`Rig::new`] with its own link source and machine options.
    fn spawn(
        clock: &kiseki_time::Clock,
        text: Option<&str>,
        source: LinkSource,
        package: Option<PathBuf>,
        machine: MachineOptions,
    ) -> Rig {
        let dir = temp_dir("rig");
        if let Some(t) = text {
            std::fs::write(dir.join("printer.kdl"), t).unwrap();
        }
        let setup = Arc::new(Setup::new(
            SetupOptions {
                deploy: None,
                config: dir.join("printer.kdl"),
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: vec![root().join("configs")],
                package,
                data: dir.join("data"),
                fw_tool: true,
                named: false,
            },
            Box::new(kiseki_machine::sim::with_model_calibration),
        ));
        setup.set_fw_host(FwHost {
            tool: Some("/opt/kiseki/bin/ks-fw".into()),
            tool_from: Some("option"),
            data: Some(dir.join("data")),
            sim: true,
            flash: Default::default(),
        });
        let lines = |e: kiseki_config::Error| -> Vec<String> {
            e.to_string().lines().map(String::from).collect()
        };
        let mut opts = DaemonOptions::new("printer", setup.load().map_err(lines), source, &dir);
        let s = setup.clone();
        opts.reload = Some(Box::new(move || s.load().map_err(lines)));
        opts.setup = Some(setup);
        opts.machine = machine;
        let daemon = Daemon::spawn(clock, opts).unwrap();
        Rig {
            daemon: Some(daemon),
            dir,
        }
    }

    fn client(&self) -> LocalClient {
        self.daemon.as_ref().unwrap().handle().client()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if std::thread::panicking() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shutdown()));
            } else {
                d.shutdown();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A simulated printer whose devices in `mismatch` run another build.
fn sim_source(
    clock: &kiseki_time::Clock,
    seed: u64,
    mismatch: &[&str],
) -> (LinkSource, kiseki_printer::SimSlot) {
    kiseki_printer::sim_source_with(
        SimOptions {
            clock: Some(clock.clone()),
            seed,
            start: Some([100.0, 100.0, 10.0]),
            ..SimOptions::default()
        },
        mismatch.iter().map(|s| s.to_string()).collect(),
    )
}

fn status(c: &LocalClient) -> FirmwareStatus {
    serde_json::from_value(c.call(Call::Setup(SetupCall::FirmwareStatus)).unwrap()).unwrap()
}

fn wait(c: &LocalClient, secs: u64, pred: impl FnMut(&StateDoc) -> bool) -> StateDoc {
    match c.wait_state(Duration::from_secs(secs), pred) {
        Some(d) => d,
        None => panic!("state not reached within {secs} s: {:#?}", c.state()),
    }
}

#[test]
fn with_no_config_there_are_no_devices_and_the_reason() {
    let r = Rig::new(1, None, &[], None);
    let s = status(&r.client());
    assert_eq!(s.config, ConfigKind::Missing);
    assert!(s.devices.is_empty());
    assert!(s.problem.unwrap().contains("no printer config file"));
    assert!(!s.session);
    assert_eq!(s.fw_tool.as_deref(), Some("/opt/kiseki/bin/ks-fw"));
    assert_eq!(s.fw_tool_from.as_deref(), Some("option"));
    assert!(!s.package && s.release.is_none() && s.saved_dir.is_none());
    assert_eq!(s.board_dirs.len(), 1);
    assert!(s.sim);
    assert!(!s.toolchain_note.is_empty());
    drop(r);

    let r = Rig::new(2, Some("format-version 1\nstepers {}\n"), &[], None);
    let s = status(&r.client());
    assert_eq!(s.config, ConfigKind::Errors);
    assert!(s.devices.is_empty());
    assert!(s.problem.unwrap().contains("line 2"));
}

/// A simulated device reports the build its config implies: it matches.
/// A config changed on disk since then needs another build, until it is
/// applied.
#[test]
fn a_simulated_device_matches_its_config_until_the_file_changes() {
    let r = Rig::new(3, Some(&fixture()), &[], None);
    let c = r.client();
    wait(&c, 30, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    let s = status(&c);
    assert_eq!(s.config, ConfigKind::Ok);
    assert!(s.session);
    assert_eq!(s.devices.len(), 1);
    let d = &s.devices[0];
    assert_eq!(
        (d.name.as_str(), d.board.as_str(), d.chip.as_str()),
        ("main", "btt-skr-mini-e3-v3.0", "STM32G0B1RE")
    );
    assert_eq!(
        (d.bootloader.as_str(), d.link.as_str()),
        ("katapult", "usb")
    );
    assert!(
        !d.simulated,
        "the board is a real one; the daemon simulates it"
    );
    let m: Vec<(&str, bool)> = d.methods.iter().map(|m| (m.id.as_str(), m.auto)).collect();
    assert_eq!(m, [("katapult-usb", true), ("probe-rs", false)]);
    assert!(d.options.iter().any(|o| o.key == "link"), "{:?}", d.options);
    assert_eq!(d.expected.len(), 16);
    assert_eq!(d.running.as_deref(), Some(d.expected.as_str()));
    assert_eq!(d.matches, Some(true));
    assert!(d.why.is_none());
    assert!(!d.saved_image, "a checkout keeps no saved images");
    let before = d.expected.clone();

    // The file changes the build (no firmware log), not yet applied.
    let changed = fixture().replace(
        "    link \"usb\" id=\"replace-with-your-id\"\n",
        "    link \"usb\" id=\"replace-with-your-id\"\n    firmware {\n        log #false\n    }\n",
    );
    assert_ne!(changed, fixture());
    std::fs::write(r.dir.join("printer.kdl"), &changed).unwrap();
    let s = status(&c);
    let d = &s.devices[0];
    assert_ne!(d.expected, before, "the log option is in the build hash");
    assert_eq!(d.running.as_deref(), Some(before.as_str()));
    assert_eq!(d.matches, Some(false));
    assert!(
        !d.mismatch_allowed,
        "the device runs what the applied config needed"
    );
    assert!(
        d.options.iter().any(|o| o.key == "log" && o.value == "off"),
        "{:?}",
        d.options
    );
}

/// A simulated device that runs another build: the bring-up refuses it,
/// and the status names what it runs and why it differs.
#[test]
fn a_device_with_another_build_is_refused_and_reported() {
    let r = Rig::new(4, Some(&fixture()), &["main"], None);
    let c = r.client();
    let doc = wait(&c, 30, |d| d.summary == Summary::NoDevice);
    assert!(
        doc.last_error
            .as_deref()
            .is_some_and(|e| e.contains("must be reflashed")),
        "{:?}",
        doc.last_error
    );
    let s = status(&c);
    assert!(!s.session);
    let d = &s.devices[0];
    assert_eq!(d.matches, Some(false));
    let running = d.running.clone().unwrap();
    assert_ne!(running, d.expected);
    assert!(d.why.is_some());
}

/// In a deploy tree each device's image is found by name in its `fw/`, and
/// the tool is given it.
#[test]
fn a_deploys_image_is_found_and_given_to_the_tool() {
    let dir = temp_dir("deploy");
    let tree = dir.join("tree");
    std::fs::create_dir_all(tree.join("fw")).unwrap();
    std::fs::write(dir.join("printer.kdl"), fixture()).unwrap();
    let with_tool = |from| {
        let setup = Setup::new(
            SetupOptions {
                deploy: Some(tree.clone()),
                config: dir.join("printer.kdl"),
                board_dirs: vec![root().join("configs/boards")],
                include_dirs: vec![root().join("configs")],
                data: dir.join("data"),
                ..SetupOptions::default()
            },
            Box::new(|c| c),
        );
        setup.set_fw_host(FwHost {
            tool: Some(tree.join("bin/ks-fw")),
            tool_from: Some(from),
            ..FwHost::default()
        });
        setup
    };
    let setup = with_tool("deploy");
    let status = || kiseki_printer::setup_firmware::status(&setup, &Default::default());
    let s = status();
    assert_eq!(s.deploy.as_deref(), Some(tree.to_str().unwrap()));
    assert!(!s.package && !s.toolchain);
    assert_eq!(s.devices[0].deployed_image, None);
    std::fs::write(
        tree.join("DEPLOY"),
        "id  x\nconfig   configs/machines/deadender.kdl\n",
    )
    .unwrap();
    let image = tree.join("fw/deadender-main.elf");
    std::fs::write(&image, "").unwrap();
    let d = status().devices.remove(0);
    assert_eq!(d.deployed_image.as_deref(), image.to_str());
    let args = kiseki_printer::setup_flash::args(&setup, &d, false);
    assert!(
        args.contains(&format!("--elf={}", image.display()).into()),
        "{args:?}"
    );
    // A tool given with --fw-tool finds its images itself.
    let s = kiseki_printer::setup_firmware::status(&with_tool("option"), &Default::default());
    assert_eq!(
        (s.deploy, s.devices[0].deployed_image.clone()),
        (None, None)
    );
    // Another config's image is not this deploy's.
    std::fs::rename(&image, tree.join("fw/printer-main.elf")).unwrap();
    assert_eq!(status().devices[0].deployed_image, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// In a release package an image saved for this build is found by name,
/// with its import time.
#[test]
fn a_saved_image_of_the_release_is_found() {
    let pkg = temp_dir("pkg");
    std::fs::create_dir_all(pkg.join("configs")).unwrap();
    std::fs::write(
        pkg.join("RELEASE"),
        "id v0.9.0\nbuilt 2026-12-15T21:04:00Z\n",
    )
    .unwrap();
    let r = Rig::new(5, Some(&fixture()), &[], Some(pkg.clone()));
    let c = r.client();
    let s = status(&c);
    assert!(s.package);
    assert_eq!(s.release.as_deref(), Some("20261215-v0.9.0"));
    let dir = r.dir.join("data").join(SAVED_DIR).join("20261215-v0.9.0");
    assert_eq!(s.saved_dir.as_deref(), Some(dir.to_str().unwrap()));
    // The data directory a hand-run `ks-fw flash` needs (`KISEKI_DATA`)
    // to find the same saved images.
    assert_eq!(
        s.data_dir.as_deref(),
        Some(r.dir.join("data").to_str().unwrap())
    );
    assert!(dir.starts_with(s.data_dir.as_deref().unwrap()));
    let d = &s.devices[0];
    assert!(!d.saved_image);
    let h = u64::from_str_radix(&d.expected, 16).unwrap();
    let st = stem("btt-skr-mini-e3-v3.0", "main", h);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{st}.elf")), "").unwrap();
    std::fs::write(
        dir.join(format!("{st}.key")),
        "kiseki saved image key 2\ninfo imported 2026-12-16T08:00:00Z\n",
    )
    .unwrap();
    let d = &status(&c).devices[0];
    assert!(d.saved_image);
    assert_eq!(
        d.saved_path.as_deref(),
        Some(format!("firmware-builds/20261215-v0.9.0/{st}.elf").as_str())
    );
    assert_eq!(d.imported.as_deref(), Some("2026-12-16T08:00:00Z"));
    drop(r);
    let _ = std::fs::remove_dir_all(&pkg);
}

/// A refusal record is what the last bring-up saw: once a retry fails
/// for another reason (the board is gone), the device is "not known"
/// again, with no stale "other build".
#[test]
fn a_refusal_record_goes_when_a_retry_does_not_reach_the_device() {
    let clock = kiseki_time::World::new(77);
    let (mut inner, _sim) = sim_source(&clock, 77, &["main"]);
    let calls = Arc::new(AtomicU32::new(0));
    let k = calls.clone();
    let source: LinkSource = Box::new(move |cfg, p| {
        if k.fetch_add(1, Ordering::SeqCst) == 0 {
            inner(cfg, p)
        } else {
            Err("no USB device with id `replace-with-your-id`".into())
        }
    });
    let r = Rig::spawn(
        &clock,
        Some(&fixture()),
        source,
        None,
        MachineOptions::default(),
    );
    let c = r.client();
    wait(&c, 30, |d| d.summary == Summary::NoDevice);
    let d = &status(&c).devices[0];
    assert_eq!(d.matches, Some(false));
    assert!(d.why.is_some());
    // The retries (every 2 s) find no device.
    wait(&c, 30, |d| {
        d.last_error
            .as_deref()
            .is_some_and(|e| e.contains("no USB device"))
    });
    assert!(calls.load(Ordering::SeqCst) >= 2);
    let d = &status(&c).devices[0];
    assert_eq!(
        (d.running.as_deref(), d.matches, d.why.as_deref()),
        (None, None, None)
    );
}

/// `--allow-firmware-mismatch`: the session comes up with a device that
/// runs another build; the status says so, apart from a config changed
/// since it was applied.
#[test]
fn an_allowed_mismatch_is_told_apart_from_a_changed_config() {
    let clock = kiseki_time::World::new(8);
    let (source, _sim) = sim_source(&clock, 8, &["main"]);
    let r = Rig::spawn(
        &clock,
        Some(&fixture()),
        source,
        None,
        MachineOptions {
            allow_firmware_mismatch: true,
            ..MachineOptions::default()
        },
    );
    let c = r.client();
    wait(&c, 30, |d| {
        d.summary == Summary::Idle && d.machine.is_some()
    });
    // The publisher's first look after the session came up.
    let s = (0..40)
        .map(|_| {
            let _ = c.wait_state(Duration::from_millis(100), |_d: &StateDoc| false);
            status(&c)
        })
        .find(|s| s.devices[0].running.is_some())
        .expect("the session's devices are published");
    assert!(s.session);
    let d = &s.devices[0];
    assert_eq!(d.matches, Some(false));
    assert!(d.mismatch_allowed);
    assert!(d.why.is_none());
}

/// `--sim-firmware-mismatch` with a name that is not a device of the
/// config fails the bring-up and says why (`ks-printer` refuses it at
/// start when the config loads).
#[test]
fn an_unknown_sim_firmware_mismatch_device_is_refused() {
    let r = Rig::new(9, Some(&fixture()), &["edy"], None);
    let c = r.client();
    let doc = wait(&c, 30, |d| d.summary == Summary::NoDevice);
    let e = doc.last_error.unwrap_or_default();
    assert!(
        e.contains("--sim-firmware-mismatch edy: not a device of the config")
            && e.contains("its devices: main"),
        "{e}"
    );
}

/// A CAN device carries its config's interface and bit rate (the page
/// writes them into the line that brings the interface up).
#[test]
fn a_can_device_carries_its_interface_and_bit_rate() {
    let text = std::fs::read_to_string(root().join("configs/printers/trident-manta-ebb36.kdl"))
        .unwrap()
        .replace(
            "link \"can\" interface=\"can0\" id=\"trident-ebb36-7572\"",
            "link \"can\" interface=\"can1\" bitrate=500000 id=\"trident-ebb36-7572\"",
        );
    assert!(text.contains("interface=\"can1\" bitrate=500000"));
    let dir = temp_dir("can");
    std::fs::write(dir.join("printer.kdl"), &text).unwrap();
    let setup = Setup::new(
        SetupOptions {
            deploy: None,
            config: dir.join("printer.kdl"),
            board_dirs: vec![root().join("configs/boards")],
            include_dirs: vec![root().join("configs")],
            package: None,
            data: dir.join("data"),
            fw_tool: false,
            named: false,
        },
        Box::new(|c| c),
    );
    let s = kiseki_printer::setup_firmware::status(&setup, &Default::default());
    assert_eq!(s.config, ConfigKind::Ok, "{:?}", s.problem);
    let can: Vec<_> = s.devices.iter().filter(|d| d.link == "can").collect();
    assert!(!can.is_empty());
    for d in can {
        assert_eq!(d.can_interface.as_deref(), Some("can1"), "{}", d.name);
        assert_eq!(d.can_bitrate, Some(500_000), "{}", d.name);
    }
    for d in s.devices.iter().filter(|d| d.link != "can") {
        assert_eq!((d.can_interface.as_deref(), d.can_bitrate), (None, None));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ks-printer` refuses an unknown `--sim-firmware-mismatch` device at
/// start when the config loads.
#[test]
#[allow(clippy::disallowed_methods)] // a real process
fn the_binary_refuses_an_unknown_sim_firmware_mismatch_device_at_start() {
    let dir = temp_dir("bin");
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_ks-printer"))
        .args([
            "exec",
            "--sim",
            "--sim-firmware-mismatch",
            "edy",
            "--config",
        ])
        .arg(root().join("configs/printers/ender3-skr-mini-test-fixture.kdl"))
        .arg("M115")
        .env("TMPDIR", &dir)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains("--sim-firmware-mismatch edy: not a device of the config"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
