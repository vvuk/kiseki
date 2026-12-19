// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The options of one firmware image, read from a resolved-options file.
//!
//! Both firmware `build.rs` files read every option through
//! [`BuildOptions`]:
//! `KISEKI_FW_BUILD_OPTIONS=<path>` names an options file (KDL, one node per
//! option: `link "usb"`; a relative path is relative to `fw/`), which
//! `cargo fw` writes. Without it the build fails at once: a bare
//! `cargo build` in `fw/` builds nothing. `KISEKI_FW_*` is the tool's
//! own prefix: `ks-fw` sets the variable and refuses one set by the
//! caller (K-775); no other variable is read.
//!
//! Values are strings (`"256"`, `"katapult@0x2000"`, `"EXP1.8,EXP1.6"`);
//! each option is validated where it is used. An empty value is the same
//! as unset, except for `board`.
//! The file format accepts a string argument for every option and a bare
//! integer for the numeric ones ([`OptionKey::is_numeric`]); [`render`]
//! writes the canonical text (declaration order, strings, no paths), so the
//! same options give the same bytes wherever the file lives.
//!
//! [`render`]: BuildOptions::render

use kiseki_kdl::{Ctx, Diagnostic, Error};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The variable naming the options file.
pub const BUILD_OPTIONS_VAR: &str = "KISEKI_FW_BUILD_OPTIONS";

macro_rules! option_keys {
    ($($variant:ident, $file:literal, $bench:literal;)*) => {
        /// One build option.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[allow(missing_docs)] // named after the option
        pub enum OptionKey { $($variant),* }

        impl OptionKey {
            /// Every option, in canonical order.
            pub const ALL: &'static [OptionKey] = &[$(OptionKey::$variant),*];

            /// The node name in an options file.
            pub fn file_name(self) -> &'static str {
                match self { $(OptionKey::$variant => $file),* }
            }

            /// Whether the option is for bench and test images only.
            pub fn is_bench(self) -> bool {
                match self { $(OptionKey::$variant => $bench),* }
            }
        }
    };
}

option_keys! {
    Board, "board", false;
    Link, "link", false;
    Bootloader, "bootloader", false;
    FlashKib, "flash-kib", false;
    DeviceId, "device-id", false;
    DeviceIdSuffix, "device-id-suffix", false;
    CanBitrate, "can-bitrate", false;
    UartBaud, "uart-baud", false;
    CanBridge, "can-bridge", false;
    I2cBus, "i2c-bus", false;
    SpiBus, "spi-bus", false;
    Accelerometer, "accelerometer", false;
    LoadCell, "load-cell", false;
    Watchdog, "watchdog", false;
    HeatWithoutWatchdog, "heat-without-watchdog", false;
    TickInRam, "tick-in-ram", false;
    StepOutput, "step-output", false;
    StatusPin, "status-pin", false;
    SparePins, "spare-pins", false;
    UnusedMotors, "unused-motors", false;
    MotorGroups, "motor-groups", false;
    SocketModules, "socket-modules", false;
    CommPinIdle, "comm-pin-idle", false;
    HardwarePwm, "hardware-pwm", false;
    Neopixel, "neopixel", false;
    Log, "log", false;
    TestPwmOutputs, "test-pwm-outputs", true;
    TestNeopixel, "test-neopixel", true;
    BootMarker, "boot-marker", true;
    StepMirror, "step-mirror", true;
    StepsPerTickLimit, "steps-per-tick-limit", true;
    MotorsOnly, "motors-only", true;
    AllowPlaceholder, "allow-placeholder", true;
    OptLevel, "opt-level", true;
    SizeBudgetPct, "size-budget-pct", true;
}

/// Baud rate of a UART host link when the printer config's `link` gives
/// none (`baud=`): what Katapult and the stock firmware of the Sovol SV06
/// ACE run, so the application and the bootloader share one rate.
pub const UART_BAUD_DEFAULT: u32 = 250_000;

/// Lowest baud rate of a UART host link: the device's largest request and
/// its reply take at most a quarter of the host's 500 ms request timeout on
/// the wire (the firmware's `kiseki_fw_support::uart_link::MIN_BAUD`,
/// tested there).
pub const UART_BAUD_MIN: u32 = 57_600;

/// Highest baud rate of a UART host link in a printer config (the firmware
/// checks the rate against its USART clock on top).
pub const UART_BAUD_MAX: u32 = 12_000_000;

/// Boards with at most this much flash (KiB) are "small": the size profile
/// (the `release-small` profile, opt-level `s`) and no defmt logging by default
/// (user decision 2026-12-05).
pub const SMALL_FLASH_KIB: u32 = 128;

/// Whether an image logs over defmt when `log` is not set: not when the
/// writable application window (`Mcu::window_kib`: the chip's flash less
/// the bootloader's offset) is [`SMALL_FLASH_KIB`] or less, yes above.
pub fn log_default(window_kib: u32) -> bool {
    window_kib > SMALL_FLASH_KIB
}

/// The `DEFMT_LOG` value an image with logging on or off is built with
/// (defmt reads it in every crate at macro expansion; `cargo fw` sets
/// it; the build scripts check that it fits).
pub fn defmt_log(on: bool) -> &'static str {
    if on { "info" } else { "off" }
}

/// Build options that no longer exist: (options-file name, what replaced
/// them). Named in an options file or `--set`, they are refused with the
/// replacement instead of being ignored (the eddy probe bus's clock and pull-ups are set at run time
/// since user decision 2026-12-02).
pub const REMOVED: &[(&str, &str)] = &[
    (
        "eddy-probe-khz",
        "the eddy probe bus clock is no longer built into the image: the device sets it at run time from the bus's `speed-khz` (board file or printer config `i2c-bus`)",
    ),
    (
        "eddy-probe-pullups",
        "the MCU's pull-ups on the eddy probe bus are no longer built into the image: the device sets them at run time from the bus's `internal-pull-ups` (board file or printer config `i2c-bus`)",
    ),
    // `eddy-probe` became the `i2c-bus` option on
    // 2026-12-08, so the help names the config node.
    (
        "eddy-probe",
        "replaced by the printer config's `i2c-bus` node since user decision 2026-12-08 (`--config-node 'i2c-bus \"b\" scl=\"main:EXP1.4\" sda=\"main:EXP1.5\"'`, or `from=\"main:<board i2c-bus>\"`; `i2c-bus` in an options file): the image opens an I2C bus, and runs the eddy probe on it, only when the printer config declares an `i2c-bus` on the device; the value is the same (a board i2c-bus name, or `<scl>,<sda>` pins), and no value means no bus (the board's first i2c-bus is no longer the default)",
    ),
    (
        "fan-pwm",
        "renamed `hardware-pwm` since user decision 2026-12-04 (`--config-node 'firmware { hardware-pwm #false }'`; `hardware-pwm` in an options file): `on` (the default) is the old `board`, `off` the old `software`",
    ),
    (
        "burst-limit",
        "renamed `steps-per-tick-limit` (K-697): the same bench-image option, now for every step output (`--set steps-per-tick-limit=N` on `cargo fw`, or `set \"steps-per-tick-limit\" \"N\"` in a test config)",
    ),
    (
        "test-fans",
        "renamed `test-pwm-outputs` since user decision 2026-12-04, same value (`--set test-pwm-outputs=...` on `cargo fw`, or `set \"test-pwm-outputs\" \"...\"` in a test config)",
    ),
];

/// The removed per-option command line flags of `cargo fw` (option
/// name, how the option is said in a config now, as a board-mode
/// `--config-node`). Read by the tool's flag refusal.
pub const FORMER_FLAGS: &[(&str, &str)] = &[
    ("link", r#"--config-node 'link "usb"'"#),
    (
        "device-id",
        r#"--config-node 'link "usb" id="eddy"' (the link restated: one node holds both)"#,
    ),
    (
        "bootloader",
        r#"--config-node 'bootloader "none"' (or 'bootloader "katapult" offset=0x2000')"#,
    ),
    ("flash-kib", "--config-node 'flash-kib 128'"),
    (
        "can-bitrate",
        r#"--config-node 'link "can" interface="can0" bitrate=500000'"#,
    ),
    (
        "eddy-probe",
        r#"--config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"' --config-node 'eddy-probe "p" bus="b" {}' (a board's own probe is built in; no probe: leave it out)"#,
    ),
    (
        "eddy-probe-khz",
        r#"the bus's `speed-khz`, set by the device at run time (no rebuild): --config-node 'i2c-bus "b" from="main:I2C1-BUS" { speed-khz 100 }'"#,
    ),
    (
        "eddy-probe-pullups",
        r#"the bus's `internal-pull-ups`, set by the device at run time (no rebuild): --config-node 'i2c-bus "b" from="main:I2C1-BUS" { internal-pull-ups #true }'"#,
    ),
    (
        "heat-without-watchdog",
        "--config-node 'heat-without-watchdog #true'",
    ),
    ("watchdog", "--config-node 'firmware { watchdog #false }'"),
    (
        "tick-in-ram",
        "--config-node 'firmware { tick-in-ram #true }'",
    ),
    (
        "step-output",
        r#"--config-node 'firmware { step-output "precise-interrupt" }'"#,
    ),
    (
        "status-pin",
        r#"--config-node 'firmware { status-pin "PB9" }'"#,
    ),
    (
        "spare-pins",
        r#"--config-node 'firmware { spare-pins "IO.1" "EXP1.3" }'"#,
    ),
    (
        "unused-motors",
        r#"--config-node 'firmware { unused-motors "MOTOR7" }'"#,
    ),
    (
        "fan-pwm",
        r#"--config-node 'firmware { hardware-pwm #false }'"#,
    ),
    (
        "neopixel",
        r#"--config-node 'neopixel "n" output="main:<chain>" { count 1 }' (no chain: leave it out)"#,
    ),
];

impl OptionKey {
    /// Whether the option's value is a number (`flash-kib 256`): only these
    /// take a bare integer in an options file; every other option takes a
    /// string (`device-id "0123456789ab"`), so a bare number cannot turn
    /// into a different string (`1_0` is 10) or fail to parse as a token.
    pub fn is_numeric(self) -> bool {
        matches!(
            self,
            OptionKey::FlashKib
                | OptionKey::CanBitrate
                | OptionKey::UartBaud
                | OptionKey::HeatWithoutWatchdog
                | OptionKey::StepsPerTickLimit
                | OptionKey::MotorsOnly
                | OptionKey::AllowPlaceholder
                | OptionKey::SizeBudgetPct
        )
    }
}

impl OptionKey {
    /// Whether the option enters the image's build hash
    /// ([`BuildOptions::shaping_text`]): the options that shape the
    /// firmware and that a printer config determines. Not the bench and
    /// test options (they have their own hash terms, or none), not `board`
    /// and `link` (the base hash holds them), not `device-id` and
    /// `device-id-suffix` (the host checks the id on its own; so every
    /// chip-suffixed device of one prefix shares one image and one hash).
    pub fn in_build_hash(self) -> bool {
        !self.is_bench()
            && !matches!(
                self,
                OptionKey::Board
                    | OptionKey::Link
                    | OptionKey::DeviceId
                    | OptionKey::DeviceIdSuffix
            )
    }
}

/// Where the options came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionsSource {
    /// Built in memory ([`BuildOptions::empty`] and [`BuildOptions::set`]:
    /// a tool resolving options, tests).
    Memory,
    /// An options file.
    File(PathBuf),
}

/// The resolved options of one image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildOptions {
    values: BTreeMap<OptionKey, String>,
    source: OptionsSource,
}

impl BuildOptions {
    /// No option set, in memory.
    pub fn empty() -> Self {
        BuildOptions {
            values: BTreeMap::new(),
            source: OptionsSource::Memory,
        }
    }

    /// Where the options came from.
    pub fn source(&self) -> &OptionsSource {
        &self.source
    }

    /// The value of an option; an empty value counts as unset.
    pub fn get(&self, key: OptionKey) -> Option<&str> {
        self.values
            .get(&key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// The value as given, even if empty (only `board` distinguishes).
    pub fn raw(&self, key: OptionKey) -> Option<&str> {
        self.values.get(&key).map(String::as_str)
    }

    /// Set an option (a tool resolving options; tests).
    pub fn set(&mut self, key: OptionKey, value: impl Into<String>) {
        self.values.insert(key, value.into());
    }

    /// Whether the image logs over defmt: the `log` option (`on`, `off`),
    /// else [`log_default`] for the board's resolved flash size.
    pub fn log_on(&self, flash_kib: u32) -> Result<bool, String> {
        match self.get(OptionKey::Log).map(str::trim) {
            None => Ok(log_default(flash_kib)),
            Some("on") => Ok(true),
            Some("off") => Ok(false),
            Some(v) => Err(format!("log \"{v}\": expected on or off")),
        }
    }

    /// These options with `log` stated: the resolved value ([`log_on`](Self::log_on)
    /// for a `window_kib` writable window) when it is not set. The firmware
    /// build scripts hash these, so the build hash always says whether the
    /// image logs, as a `cargo fw` build's does (it states `log`
    /// always); two images that differ in logging never share a hash.
    pub fn with_resolved_log(&self, window_kib: u32) -> Result<BuildOptions, String> {
        let on = self.log_on(window_kib)?;
        let mut o = self.clone();
        o.set(OptionKey::Log, if on { "on" } else { "off" });
        Ok(o)
    }

    /// A firmware build script's logging check: whether the image logs
    /// ([`log_on`](Self::log_on)), and that `DEFMT_LOG` (`defmt_log_env`, as
    /// the script sees it) fits. defmt reads `DEFMT_LOG` in every crate at
    /// macro expansion and a build script cannot set it for them. Logging
    /// off needs `off` exactly (anything else links the logger); logging
    /// on needs any level but `off` (`info` is what `cargo fw` and
    /// `fw/.cargo/config.toml` set). So logging-on images of different
    /// levels share one build hash: accepted for debug and bench builds. A
    /// mismatch only happens to a cargo run by hand, so the error points to
    /// `cargo fw`, which sets both.
    pub fn check_log(
        &self,
        board: &str,
        flash_kib: u32,
        defmt_log_env: Option<&str>,
    ) -> Result<bool, String> {
        let on = self.log_on(flash_kib)?;
        let got = defmt_log_env.unwrap_or("").trim();
        let fits = if on {
            !got.is_empty() && got != "off"
        } else {
            got == "off"
        };
        if fits {
            return Ok(on);
        }
        let set = self.get(OptionKey::Log);
        let why = match set {
            Some(v) => format!("log \"{v}\""),
            None => format!("the default for a {flash_kib} KiB writable window"),
        };
        let state = if on { "on" } else { "off" };
        Err(format!(
            "board {board}: defmt logging is {state} for this image ({why}) but DEFMT_LOG is `{got}` \
             (it must be `{}`).\n\
             Build it with `cargo fw build`: it sets DEFMT_LOG from the config's `firmware {{ log }}`",
            defmt_log(on),
        ))
    }

    /// Whether any option other than the bench and test ones is set.
    pub fn has_firmware_options(&self) -> bool {
        OptionKey::ALL
            .iter()
            .any(|k| !k.is_bench() && self.get(*k).is_some())
    }

    /// The canonical text of the options (declaration order, string
    /// arguments, set options only), the same wherever the file lives.
    pub fn render(&self) -> String {
        let mut s = String::new();
        for k in OptionKey::ALL {
            if let Some(v) = self.values.get(k) {
                s.push_str(k.file_name());
                s.push_str(" \"");
                for c in v.chars() {
                    match c {
                        '\\' => s.push_str("\\\\"),
                        '"' => s.push_str("\\\""),
                        '\n' => s.push_str("\\n"),
                        '\r' => s.push_str("\\r"),
                        '\t' => s.push_str("\\t"),
                        c => s.push(c),
                    }
                }
                s.push_str("\"\n");
            }
        }
        s
    }

    /// The canonical text of the options that enter the build hash
    /// ([`OptionKey::in_build_hash`]; set ones, declaration order, values
    /// canonicalised by [`canonical_value`]). The same text whichever way
    /// the options were given (file or in memory) and however the value
    /// was spelled; an option stated at its context-free default is the
    /// same as one left out.
    pub fn shaping_text(&self) -> String {
        let mut keep = BuildOptions::empty();
        for k in OptionKey::ALL.iter().filter(|k| k.in_build_hash()) {
            if let Some(v) = self.get(*k).and_then(|v| canonical_value(*k, v)) {
                keep.set(*k, v);
            }
        }
        keep.render()
    }

    /// The build hash of an image built with these options on top of the
    /// base hash (`Device::build_hash`: board and link) and no extra cargo
    /// feature: what the firmware build script reports and the host
    /// expects.
    pub fn build_hash(&self, base: u64) -> u64 {
        self.build_hash_with_features(base, &[])
    }

    /// [`build_hash`](Self::build_hash) for an image built with cargo
    /// features beyond the chip feature (`watchdog-test`, `bench-stream`,
    /// ...; see [`extra_features`]): the names are folded in, sorted, so
    /// such an image never passes as the config's. No features: the hash
    /// of a plain build, unchanged.
    ///
    /// The upper half of `base` (the must-match word,
    /// [`crate::build_word`]) is kept; the lower half, the config hash, is
    /// the hash of `base`, the options and the features.
    pub fn build_hash_with_features(&self, base: u64, features: &[String]) -> u64 {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"kiseki-build-options-v3\n");
        h.update(base.to_be_bytes());
        h.update(self.shaping_text().as_bytes());
        let mut fs: Vec<&str> = features.iter().map(String::as_str).collect();
        fs.sort_unstable();
        fs.dedup();
        if !fs.is_empty() {
            h.update(b"\0features\n");
            for f in fs {
                h.update(f.as_bytes());
                h.update(b"\n");
            }
        }
        let d = h.finalize();
        let mut b = [0u8; 4];
        b.copy_from_slice(&d[..4]);
        keep_word(base, u32::from_be_bytes(b))
    }

    /// The build hash an image built with these options and `features`
    /// reports: [`build_hash_with_features`](Self::build_hash_with_features)
    /// with a term on top for each set bench option that changes the image
    /// ([`IMAGE_BENCH_OPTIONS`]), so a bench image never passes as a config's
    /// (bring-up, or `cargo fw flash --elf`). The one function both
    /// firmware build scripts and `cargo fw` compute it with. No bench
    /// option set: exactly `build_hash_with_features`, so every image built
    /// from a printer config keeps its hash.
    pub fn image_build_hash(&self, base: u64, features: &[String]) -> u64 {
        let mut h = self.build_hash_with_features(base, features);
        if let Some(s) = self.get(OptionKey::TestPwmOutputs) {
            h = test_pwm_outputs_hash(h, s);
        }
        if let Some(s) = self.get(OptionKey::TestNeopixel) {
            h = test_neopixel_hash(h, s);
        }
        // An unparsable limit fails the firmware build; it adds nothing here.
        if let Some(n) = self
            .get(OptionKey::StepsPerTickLimit)
            .and_then(|v| v.parse::<u32>().ok())
        {
            h = steps_per_tick_limit_hash(h, n);
        }
        if let Some(s) = self.get(OptionKey::StepMirror) {
            h = fnv_term(h, b"kiseki-step-mirror\n", s.trim().as_bytes());
        }
        if let Some(s) = self.get(OptionKey::BootMarker) {
            h = fnv_term(h, b"kiseki-boot-marker\n", s.trim().as_bytes());
        }
        if let Some(s) = self.get(OptionKey::MotorsOnly) {
            h = fnv_term(h, b"kiseki-motors-only\n", s.trim().as_bytes());
        }
        h
    }

    /// Parse an options file's text (`file` names it in diagnostics).
    ///
    /// Strict: every node is a known option name with exactly one string
    /// or integer argument, no properties, no children, each once.
    pub fn parse(file: &Path, src: &str) -> Result<Self, Error> {
        use kiseki_kdl::kdl::KdlValue;
        let mut ctx = Ctx::new(file, src);
        let mut values = BTreeMap::new();
        if let Some(doc) = kiseki_kdl::parse_document(&mut ctx) {
            let names: Vec<&str> = OptionKey::ALL.iter().map(|k| k.file_name()).collect();
            for node in doc.nodes() {
                let name = node.name().value();
                let off = node.name().span().offset();
                if let Some((_, why)) = REMOVED.iter().find(|r| r.0 == name) {
                    ctx.err_help(
                        off,
                        format!("build option `{name}` was removed"),
                        Some(format!("{why}; delete this line")),
                    );
                    continue;
                }
                let Some(key) = OptionKey::ALL.iter().find(|k| k.file_name() == name) else {
                    ctx.err_help(
                        off,
                        format!("unknown build option `{name}`"),
                        Some(format!(
                            "{}options are: {}",
                            kiseki_kdl::did_you_mean(name, names.iter().copied()),
                            names.join(", ")
                        )),
                    );
                    continue;
                };
                kiseki_kdl::shape(&mut ctx, node, 1, &[], false);
                let mut args = kiseki_kdl::args(node);
                let value = match args.next() {
                    None => {
                        ctx.err(off, format!("`{name}` needs a value"));
                        continue;
                    }
                    Some(e) => match e.value() {
                        KdlValue::String(s) => s.clone(),
                        KdlValue::Integer(i) if key.is_numeric() => i.to_string(),
                        KdlValue::Integer(i) => {
                            ctx.err_help(
                                e.span().offset(),
                                format!("`{name}` takes a string, found the number {i}"),
                                Some(format!("write it in quotes: {name} \"{i}\"")),
                            );
                            continue;
                        }
                        v => {
                            ctx.err(
                                e.span().offset(),
                                format!("`{name}`: expected a string or an integer, found `{v}`"),
                            );
                            continue;
                        }
                    },
                };
                if values.insert(*key, value).is_some() {
                    ctx.err(node.span().offset(), format!("duplicate `{name}`"));
                }
            }
        }
        if ctx.errors.is_empty() {
            Ok(BuildOptions {
                values,
                source: OptionsSource::File(file.to_path_buf()),
            })
        } else {
            Err(Error(ctx.errors))
        }
    }

    /// Read the options of a build from an environment: the options file
    /// `KISEKI_FW_BUILD_OPTIONS` names. No file named is an error (a bare
    /// `cargo build` in `fw/`). `var` reads one variable, `read` one file.
    pub fn from_env_with(
        var: &dyn Fn(&str) -> Option<String>,
        read: &dyn Fn(&Path) -> std::io::Result<String>,
    ) -> Result<Self, Error> {
        let Some(path) = var(BUILD_OPTIONS_VAR).filter(|v| !v.is_empty()) else {
            return Err(Error(vec![Diagnostic::file(
                Path::new(BUILD_OPTIONS_VAR),
                "no build options: firmware images are built with `cargo fw` \
                 (fw/README.md); a bare `cargo build` in fw/ builds nothing"
                    .to_string(),
                Some(
                    "`cargo fw build --config <printer.kdl> --device NAME`, `cargo fw build --board <board-id>`, \
                     or `cargo fw build --test-config fw/test-configs/<name>.kdl`"
                        .to_string(),
                ),
            )]));
        };
        let path = PathBuf::from(path);
        // A relative path is resolved against the `fw/` workspace root, the
        // parent of the firmware crate's manifest directory (a checked-in
        // file for rust-analyzer: `fw/rust-analyzer.toml`).
        let path = if path.is_absolute() {
            path
        } else {
            match var("CARGO_MANIFEST_DIR").filter(|v| !v.is_empty()) {
                Some(m) => match Path::new(&m).parent() {
                    Some(fw) => fw.join(&path),
                    None => path,
                },
                None => {
                    return Err(Error(vec![Diagnostic::file(
                        &path,
                        format!(
                            "{BUILD_OPTIONS_VAR} is a relative path and CARGO_MANIFEST_DIR is not set: \
                             give an absolute path, or one relative to fw/ from a cargo build"
                        ),
                        None,
                    )]));
                }
            }
        };
        let src = read(&path).map_err(|e| {
            Error(vec![Diagnostic::file(
                &path,
                format!("cannot read the build options file: {e}"),
                None,
            )])
        })?;
        Self::parse(&path, &src)
    }

    /// [`from_env_with`](Self::from_env_with) on the process environment
    /// and file system.
    pub fn from_process_env() -> Result<Self, Error> {
        Self::from_env_with(&|k| std::env::var(k).ok(), &|p| std::fs::read_to_string(p))
    }

    /// The `cargo:rerun-if-*` lines a build script must print: the
    /// variable naming the options file, and the file itself.
    pub fn rerun_lines(&self) -> Vec<String> {
        let mut v = vec![format!("cargo:rerun-if-env-changed={BUILD_OPTIONS_VAR}")];
        if let OptionsSource::File(p) = &self.source {
            v.push(format!("cargo:rerun-if-changed={}", p.display()));
        }
        v
    }
}

/// The device-instance choices an options file states (`link`,
/// `bootloader`, `flash-kib`; no jumpers): what both firmware build scripts
/// and `cargo fw`'s plan resolve the board with, so the two compute
/// the same build hash (review finding 1 of K-622).
pub fn device_choices(o: &BuildOptions) -> Result<crate::DeviceChoices, String> {
    use crate::model::Bootloader;
    let bootloader = match o.get(OptionKey::Bootloader).map(str::trim) {
        None => None,
        Some("none") => Some(Bootloader::None),
        Some(v) => {
            let parsed = v.split_once('@').and_then(|(kind, off)| {
                let off = off.trim();
                let offset = match off.strip_prefix("0x").or_else(|| off.strip_prefix("0X")) {
                    Some(h) => u32::from_str_radix(&h.replace('_', ""), 16).ok(),
                    None => off.replace('_', "").parse().ok(),
                }?;
                Some(Bootloader::Kind {
                    kind: kind.trim().to_string(),
                    offset,
                })
            });
            Some(parsed.ok_or_else(|| {
                format!(
                    "bootloader \"{v}\": expected `none` or `<kind>@<offset>`, e.g. \
                     `katapult@0x2000`"
                )
            })?)
        }
    };
    let flash_kib = match o.get(OptionKey::FlashKib).map(str::trim) {
        None => None,
        Some(v) => Some(
            v.replace('_', "")
                .parse()
                .map_err(|_| format!("flash-kib \"{v}\" is not a number"))?,
        ),
    };
    Ok(crate::DeviceChoices {
        link: o.get(OptionKey::Link).map(str::to_string),
        bootloader,
        flash_kib,
        jumpers: Default::default(),
    })
}

/// The device id an image is built with, from `device-id` and
/// `device-id-suffix` (both firmware build scripts): `None` (derived from
/// the chip UID at run time), or the id or prefix and whether the chip
/// suffix is appended (`-xxxx`, `kiseki_proto::identity::chip_suffixed_id`).
/// `device-id-suffix` takes `chip` only, needs `device-id` (the prefix),
/// and the prefix leaves room for the suffix.
pub fn device_id_spec(o: &BuildOptions) -> Result<Option<(String, bool)>, String> {
    let max = kiseki_proto::DEVICE_ID_MAX;
    let id = o.get(OptionKey::DeviceId).map(str::to_string);
    let suffix = match o.get(OptionKey::DeviceIdSuffix).map(str::trim) {
        None => false,
        Some("chip") => true,
        Some(v) => {
            return Err(format!(
                "device-id-suffix \"{v}\" (`id-suffix=` on the link): the only suffix is `chip` (the first 4 hex digits of the chip's Katapult CAN UUID)"
            ));
        }
    };
    let Some(id) = id else {
        return if suffix {
            Err("device-id-suffix \"chip\" needs device-id (the link's `id=`): the prefix the chip suffix is appended to".into())
        } else {
            Ok(None)
        };
    };
    if let Err(e) = kiseki_proto::identity::check_device_id(id.as_bytes()) {
        return Err(format!(
            "device-id {id:?}: {e} (1 to {max} characters of a-z, 0-9 and -)"
        ));
    }
    let pmax = kiseki_proto::identity::CHIP_SUFFIX_PREFIX_MAX;
    if suffix && id.len() > pmax {
        return Err(format!(
            "device-id {id:?} with id-suffix \"chip\": the prefix is {} characters, at most {pmax} leave room for the `-xxxx` suffix ({max} in all)",
            id.len()
        ));
    }
    Ok(Some((id, suffix)))
}

/// The bench options that change the image and so add a term to
/// [`BuildOptions::image_build_hash`]. The other bench options do not change
/// the bytes of an image that builds: `allow-placeholder` only lets a board
/// with placeholders build (the board's content, placeholders included, is in
/// the base hash), `opt-level` only checks the Cargo profile's level,
/// `size-budget-pct` only moves a link-time size assertion.
pub const IMAGE_BENCH_OPTIONS: &[OptionKey] = &[
    OptionKey::TestPwmOutputs,
    OptionKey::TestNeopixel,
    OptionKey::StepsPerTickLimit,
    OptionKey::StepMirror,
    OptionKey::BootMarker,
    OptionKey::MotorsOnly,
];

/// `base` with its lower half (the config hash) replaced by `config`: the
/// upper half, the must-match word, never changes with options.
fn keep_word(base: u64, config: u32) -> u64 {
    (base & 0xFFFF_FFFF_0000_0000) | u64::from(config)
}

/// `base` mixed with `salt` and `value` (FNV-1a 64, folded to 32 bits, in
/// the lower half): one bench term.
fn fnv_term(base: u64, salt: &[u8], value: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in base.to_be_bytes().iter().chain(salt).chain(value) {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // The fold keeps both halves' bits; truncation intended.
    keep_word(base, (h ^ (h >> 32)) as u32)
}

/// The device build hash of a test-PWM-output image: `base` mixed with the
/// `test-pwm-outputs` spec (FNV-1a 64), so a host never takes it,
/// whose PWM output indices are the test pins, for the board's normal image.
pub fn test_pwm_outputs_hash(base: u64, spec: &str) -> u64 {
    // The salt keeps the option's old name (`test-fans`, renamed 2026-12-04):
    // changing it would change every test image's hash for no reason.
    fnv_term(base, b"kiseki-test-fans\n", spec.trim().as_bytes())
}

/// The device build hash of a test-chain image: `base` mixed with the
/// `test-neopixel` spec, as [`test_pwm_outputs_hash`].
pub fn test_neopixel_hash(base: u64, spec: &str) -> u64 {
    fnv_term(base, b"kiseki-test-neopixel\n", spec.trim().as_bytes())
}

/// The device build hash of a bench image with a hand-set steps-per-tick
/// limit (`steps-per-tick-limit n`; named `burst-limit` before K-697, whose
/// salt was `kiseki-burst-limit`): `base` mixed with `n`, so a printer config's
/// bring-up refuses the image instead of planning to a limit the board may
/// not sustain.
pub fn steps_per_tick_limit_hash(base: u64, n: u32) -> u64 {
    fnv_term(base, b"kiseki-steps-per-tick-limit\n", &n.to_be_bytes())
}

/// The cargo features of a firmware build that are not a chip feature and
/// not `default`, from the `CARGO_FEATURE_*` variables a build script sees
/// (`vars`: the process environment), as lower-case names with `-`
/// (`WATCHDOG_TEST` is `watchdog-test`), sorted. They enter the build hash
/// ([`BuildOptions::build_hash_with_features`]).
pub fn extra_features(
    vars: impl Iterator<Item = (String, String)>,
    chip_features: &[&str],
) -> Vec<String> {
    let mut out: Vec<String> = vars
        .filter_map(|(k, _)| k.strip_prefix("CARGO_FEATURE_").map(str::to_string))
        .map(|f| f.to_ascii_lowercase().replace('_', "-"))
        .filter(|f| f != "default" && !chip_features.iter().any(|c| c.replace('_', "-") == *f))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// A register-bus driver module of the `socket-modules` option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketModuleKind {
    /// A TMC2209 module on the socket's single-wire line.
    Tmc2209,
    /// A TMC5160 module in SPI mode: the socket's line is its chip select.
    Tmc5160,
}

impl SocketModuleKind {
    /// The name in the option and in a printer config's `driver` line.
    pub fn name(self) -> &'static str {
        match self {
            SocketModuleKind::Tmc2209 => "tmc2209",
            SocketModuleKind::Tmc5160 => "tmc5160",
        }
    }
}

/// One entry of the `socket-modules` option: the
/// register-bus driver module a printer config puts into a board socket
///. `plain` modules and
/// sockets without a module are not listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketModule {
    /// The socket's board stepper name (`"M1"`).
    pub motor: String,
    /// The module.
    pub kind: SocketModuleKind,
    /// TMC2209 UART address, 0..=3 (0 for a TMC5160).
    pub address: u8,
}

impl SocketModule {
    /// Parse one entry, `<motor>=<kind>[@<address>]` (`M5=tmc2209@1`;
    /// address 0 when left out; a TMC5160 takes none).
    pub fn parse(entry: &str) -> Result<SocketModule, String> {
        let e = entry.trim();
        let Some((motor, rest)) = e.split_once('=') else {
            return Err(format!(
                "socket module `{e}`: expected `<motor>=<kind>[@<address>]`, e.g. `M1=tmc2209`"
            ));
        };
        let motor = motor.trim();
        if motor.is_empty() {
            return Err(format!("socket module `{e}`: no motor before `=`"));
        }
        let (kind, address) = match rest.split_once('@') {
            Some((k, a)) => (k.trim(), Some(a.trim())),
            None => (rest.trim(), None),
        };
        let kind = match kind {
            "tmc2209" => SocketModuleKind::Tmc2209,
            "tmc5160" => SocketModuleKind::Tmc5160,
            "plain" => {
                return Err(format!(
                    "socket module `{e}`: a `plain` module has no register interface and is not listed (leave the socket out)"
                ));
            }
            k => {
                return Err(format!(
                    "socket module `{e}`: unknown module `{k}` (modules: tmc2209, tmc5160)"
                ));
            }
        };
        let address = match (kind, address) {
            (_, None) => 0,
            (SocketModuleKind::Tmc5160, Some(_)) => {
                return Err(format!(
                    "socket module `{e}`: a TMC5160 module has no address (its chip select picks it)"
                ));
            }
            (SocketModuleKind::Tmc2209, Some(a)) => match a.parse::<u8>() {
                Ok(n) if n <= 3 => n,
                _ => {
                    return Err(format!(
                        "socket module `{e}`: TMC2209 address `{a}`: expected 0 to 3 (the module's MS1/MS2)"
                    ));
                }
            },
        };
        Ok(SocketModule {
            motor: motor.to_string(),
            kind,
            address,
        })
    }

    /// The entry in its canonical spelling (no `@0`).
    pub fn render(&self) -> String {
        match self.address {
            0 => format!("{}={}", self.motor, self.kind.name()),
            a => format!("{}={}@{a}", self.motor, self.kind.name()),
        }
    }
}

/// Parse a `socket-modules` value: a comma list of [`SocketModule`]
/// entries, each motor at most once. Empty: no modules.
pub fn parse_socket_modules(v: &str) -> Result<Vec<SocketModule>, String> {
    let mut out: Vec<SocketModule> = Vec::new();
    for e in v.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let m = SocketModule::parse(e)?;
        if out.iter().any(|o| o.motor == m.motor) {
            return Err(format!(
                "socket modules: motor `{}` is listed twice",
                m.motor
            ));
        }
        out.push(m);
    }
    Ok(out)
}

/// The `socket-modules` value of `modules`, in the order given (callers
/// give board motor order, the canonical one).
pub fn render_socket_modules(modules: &[SocketModule]) -> String {
    modules
        .iter()
        .map(SocketModule::render)
        .collect::<Vec<_>>()
        .join(",")
}

/// The state a socket's comm pin is held in while no module uses it (the
/// `comm-pin-idle` option).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommPinIdle {
    /// Input with the MCU's pull-up (the default).
    PullUp,
    /// Input with the MCU's pull-down.
    PullDown,
    /// Input, no pull.
    Float,
    /// Never configured by the image.
    Untouched,
    /// Push-pull output, low.
    Low,
    /// Push-pull output, high.
    High,
}

impl CommPinIdle {
    /// Every state, in the order the docs list them.
    pub const ALL: [CommPinIdle; 6] = [
        CommPinIdle::PullUp,
        CommPinIdle::PullDown,
        CommPinIdle::Float,
        CommPinIdle::Untouched,
        CommPinIdle::Low,
        CommPinIdle::High,
    ];

    /// The name in the option and in the config.
    pub fn name(self) -> &'static str {
        match self {
            CommPinIdle::PullUp => "pull-up",
            CommPinIdle::PullDown => "pull-down",
            CommPinIdle::Float => "float",
            CommPinIdle::Untouched => "untouched",
            CommPinIdle::Low => "low",
            CommPinIdle::High => "high",
        }
    }

    /// Parse a state name.
    pub fn parse(s: &str) -> Result<CommPinIdle, String> {
        CommPinIdle::ALL
            .into_iter()
            .find(|v| v.name() == s.trim())
            .ok_or_else(|| {
                format!(
                    "unknown idle state `{}` (states: pull-up, pull-down, float, untouched, low, high)",
                    s.trim()
                )
            })
    }

    /// Whether the pin is a push-pull output.
    pub fn is_output(self) -> bool {
        matches!(self, CommPinIdle::Low | CommPinIdle::High)
    }
}

/// Parse a `comm-pin-idle` value: a comma list of `<motor>=<state>`, each
/// motor at most once. Entries naming `pull-up` are kept (callers drop
/// them with [`render_comm_pin_idle`]).
pub fn parse_comm_pin_idle(v: &str) -> Result<Vec<(String, CommPinIdle)>, String> {
    let mut out: Vec<(String, CommPinIdle)> = Vec::new();
    for e in v.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let Some((motor, state)) = e.split_once('=') else {
            return Err(format!(
                "comm pin idle `{e}`: expected `<motor>=<state>`, e.g. `M2=low`"
            ));
        };
        let motor = motor.trim();
        if motor.is_empty() {
            return Err(format!("comm pin idle `{e}`: no motor before `=`"));
        }
        let state = CommPinIdle::parse(state).map_err(|m| format!("comm pin idle `{e}`: {m}"))?;
        if out.iter().any(|o| o.0 == motor) {
            return Err(format!("comm pin idle: motor `{motor}` is listed twice"));
        }
        out.push((motor.to_string(), state));
    }
    Ok(out)
}

/// The `comm-pin-idle` value of `entries` in the order given (callers give
/// board motor order), the default `pull-up` entries dropped.
pub fn render_comm_pin_idle(entries: &[(String, CommPinIdle)]) -> String {
    entries
        .iter()
        .filter(|e| e.1 != CommPinIdle::PullUp)
        .map(|e| format!("{}={}", e.0, e.1.name()))
        .collect::<Vec<_>>()
        .join(",")
}

/// The value of a hashed option in its canonical spelling, or `None` when
/// it is the same as leaving the option out. The one function for the
/// tool, the host and both build scripts, so that equal firmware gets one
/// hash: whitespace, list separators, numbers (`01000000`), the bootloader
/// offset (`0x2000` or `8192`), the socket modules (`M1=tmc2209@0` is
/// `M1=tmc2209`), and the context-free defaults (`step-output burst`, `hardware-pwm
/// on`, `can-bitrate 1000000`, `uart-baud 250000`, `heat-without-watchdog 0`, `watchdog on`, `spi-bus off`,
/// `i2c-bus off`). The values the build scripts match are case-sensitive, so
/// case is not folded. NOT folded: `neopixel off` (equal to unset only on
/// some boards), which is kept as written.
pub fn canonical_value(key: OptionKey, v: &str) -> Option<String> {
    let list = |v: &str| {
        let items: Vec<&str> = v
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        (!items.is_empty()).then(|| items.join(","))
    };
    let dflt = |v: &str, d: &str| (v != d).then(|| v.to_string());
    match key {
        OptionKey::Watchdog => dflt(v.trim(), "on"),
        OptionKey::SparePins | OptionKey::UnusedMotors => list(v),
        // Groups separated by `,`, members by `+`; whitespace dropped, the
        // order kept (the resolver refuses any but board order).
        OptionKey::MotorGroups => {
            let groups: Vec<String> = v
                .split(',')
                .map(|g| {
                    g.split('+')
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .collect::<Vec<_>>()
                        .join("+")
                })
                .filter(|g| !g.is_empty())
                .collect();
            (!groups.is_empty()).then(|| groups.join(","))
        }
        // Parsed and rendered (`@0` dropped, spaces gone) when it parses;
        // the order is kept (the resolver refuses any but board order).
        OptionKey::SocketModules => match parse_socket_modules(v) {
            Ok(m) => (!m.is_empty()).then(|| render_socket_modules(&m)),
            Err(_) => list(v),
        },
        // Parsed and rendered with the `pull-up` entries dropped when it
        // parses; the order is kept (the resolver refuses any but board
        // order).
        OptionKey::CommPinIdle => match parse_comm_pin_idle(v) {
            Ok(m) => Some(render_comm_pin_idle(&m)).filter(|s| !s.is_empty()),
            Err(_) => list(v),
        },
        OptionKey::StepOutput => dflt(v.trim(), "burst"),
        OptionKey::HardwarePwm => dflt(v.trim(), "on"),
        OptionKey::HeatWithoutWatchdog => dflt(v.trim(), "0"),
        // No bus is the same as leaving the option out.
        OptionKey::SpiBus | OptionKey::I2cBus | OptionKey::Accelerometer | OptionKey::LoadCell => {
            list(v).filter(|s| s != "off")
        }
        OptionKey::CanBitrate => match v.trim().parse::<u32>() {
            Ok(1_000_000) => None,
            Ok(n) => Some(n.to_string()),
            Err(_) => Some(v.trim().to_string()),
        },
        OptionKey::UartBaud => match v.trim().parse::<u32>() {
            Ok(UART_BAUD_DEFAULT) => None,
            Ok(n) => Some(n.to_string()),
            Err(_) => Some(v.trim().to_string()),
        },
        OptionKey::FlashKib => Some(
            v.trim()
                .parse::<u32>()
                .map_or_else(|_| v.trim().to_string(), |n| n.to_string()),
        ),
        OptionKey::Bootloader => {
            let v = v.trim();
            let parsed = v.split_once('@').and_then(|(kind, off)| {
                let off = off.trim();
                let n = match off.strip_prefix("0x") {
                    Some(h) => u32::from_str_radix(h, 16).ok(),
                    None => off.parse::<u32>().ok(),
                }?;
                Some(format!("{}@{n:#x}", kind.trim()))
            });
            Some(parsed.unwrap_or_else(|| v.to_string()))
        }
        _ => Some(v.trim().to_string()).filter(|s| !s.is_empty()),
    }
}
