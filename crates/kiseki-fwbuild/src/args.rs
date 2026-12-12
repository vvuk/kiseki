// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The command line.
//!
//! ```text
//! cargo build-fw <printer.kdl> [--device <name>] [common]
//! cargo build-fw <board.board.kdl | board-id> --board [--config-node KDL].. [common]
//! cargo build-fw <test-config.kdl> [common]
//! ```

use kiseki_board::build_options::OptionKey;

/// The generic firmware-option flags of the first board mode, removed
/// (`docs/board-mode-config-proposal.md` 2.4, user decision 2026-12-02): each
/// is refused with the `--config-node` that says the same. The table lives
/// in `kiseki-board`, which refuses the former option variables with it.
pub use kiseki_board::build_options::FORMER_FLAGS as REMOVED_FLAGS;

/// Every flag the parser takes (for did-you-mean).
const KNOWN: &[&str] = &[
    "board",
    "config-node",
    "device",
    "set",
    "features",
    "out",
    "clippy",
    "print",
    "board-dir",
    "include-dir",
    "flash",
    "flash-method",
    "port",
    "probe",
    "force-release",
    "allow-link-change",
    "force-firmware-change",
    "yes",
    "dead-board",
    "accept-unknown-state",
    "usb-path",
    "uf2-dir",
    "katapult-uuid",
    "can-interface",
    "elf",
    "run",
    "options-file",
];

/// The parsed command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// Board file path or board id.
    pub input: String,
    /// `--board`: generic mode.
    pub board_mode: bool,
    /// `--device NAME` (printer-config mode).
    pub device: Option<String>,
    /// Bench options set by `--set`, in the order given.
    pub options: Vec<(OptionKey, String)>,
    /// `--config-node` values (board mode), in the order given: KDL text, or
    /// `@file` (relative to the caller's directory).
    pub config_nodes: Vec<String>,
    /// `--board-dir DIR` (printer-config mode, repeatable): directories
    /// searched for boards before the config's own, the order `kiseki-printer`
    /// uses.
    pub board_dirs: Vec<String>,
    /// `--include-dir DIR` (printer-config mode, repeatable).
    pub include_dirs: Vec<String>,
    /// Extra cargo features (`--features`).
    pub features: Vec<String>,
    /// `--out DIR`.
    pub out: Option<String>,
    /// `--clippy`.
    pub clippy: bool,
    /// `--print`.
    pub print: bool,
    /// The flash step's flags (`--flash` and the ones that need it).
    pub flash: Option<FlashArgs>,
    /// `--flash` itself was given.
    pub flash_on: bool,
    /// `--elf FILE` (with `--flash`): flash this prebuilt image instead of
    /// building one (relative to the caller's directory).
    pub elf: Option<String>,
    /// `--options-file PATH`: write the resolved options there, build nothing.
    pub options_file: Option<String>,
    /// A test config's body (board mode): its path, and its text with the
    /// `test-build` header blanked; one config layer before `config_nodes`
    /// (set by [`crate::testcfg`], never by the command line).
    pub test_layer: Option<(std::path::PathBuf, String)>,
}

/// The flags of the flash step (`docs/firmware-flash-proposal.md` section 5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlashArgs {
    /// `--flash-method`.
    pub method: Option<String>,
    /// `--port TTY`.
    pub port: Option<String>,
    /// `--probe VID:PID[:SERIAL]`.
    pub probe: Option<String>,
    /// `--force-release`.
    pub force_release: bool,
    /// `--allow-link-change`: flash an image for another link kind than
    /// the board's running image.
    pub allow_link_change: bool,
    /// `--force-firmware-change`: flash an image for another CPU, flash
    /// size or boot2, bootloader offset or board (and any link).
    pub force_firmware_change: bool,
    /// `--yes`.
    pub yes: bool,
    /// `--dead-board`.
    pub dead_board: bool,
    /// `--accept-unknown-state`.
    pub accept_unknown_state: bool,
    /// `--usb-path PATH`.
    pub usb_path: Option<String>,
    /// `--uf2-dir DIR`.
    pub uf2_dir: Option<String>,
    /// `--katapult-uuid UUID` (parsed: wire order).
    pub katapult_uuid: Option<[u8; 6]>,
    /// `--can-interface IF`.
    pub can_interface: Option<String>,
    /// `--run`: the probe-rs pre-flight, then `probe-rs run`.
    pub run: bool,
}

/// The usage text.
pub const USAGE: &str = r#"usage: cargo build-fw <printer.kdl> --device NAME [common]
       cargo build-fw <board.board.kdl | board-id> --board [--config-node KDL].. [common]
       cargo build-fw <test-config.kdl> [--print] [--clippy] [--out DIR] [flash]

test config mode (fw/test-configs/, docs/fw-test-configs-proposal.md): a .kdl file whose
first node is `test-build board="<id or path>"` (board mode; the rest of the file is its
config nodes) or `test-build config="<printer.kdl>" device="<name>"`; paths are relative
to the file. Children: `clippy`, `tick-code` (the checks scripts/check-fw.sh runs; --print
lists them on its `test:` line), `features "<f>"..`, `set "<bench-key>" <value>`. --print
also shows `same as:`, the equivalent command. --board, --device, --config-node, --set,
--features, --board-dir and --include-dir are refused: the file names them itself.

printer-config mode (the usual way): the options come from the config
  <printer.kdl> a printer config (configs/printers/...); its `device` NAME is built:
                board, link, bootloader, flash size, device id (`link id=`), CAN bit rate,
                the eddy probe bus, the accelerometer, the LED driver and the device's
                `firmware { }` node.
                --config-node is not taken here; edit the config.
  --device NAME the device (may be left out when the config has exactly one)

board mode: a board with no printer config (an in-memory config with one device
`main` on the board, its first link; docs/user/04-building-firmware.md)
  <board>       a board file, or the id of configs/boards/<id>.board.kdl
  --board       build the board itself
  --config-node KDL   one or more config nodes added to that config, repeatable, in order;
                `@FILE` reads them from a file. Device children (link, jumper, bootloader,
                flash-kib, heat-without-watchdog, firmware, ...) go into `device "main"`
                and replace the one of the same name; other nodes are top-level (same type
                and name replaces, `remove "<type>" "<name>"` takes one out). Examples:
                  --config-node 'link "usb" id="eddy"'
                  --config-node 'firmware { step-output "precise-interrupt"; watchdog #false }'
                  --config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'
                  --config-node 'eddy-probe "p" bus="b" {}'
                  --config-node 'spi-bus "s" from="main:SPI2"'
                  --config-node 'accelerometer "a" from="main:ADXL345" bus="s"'
                (`--print` shows the config made)

common:
  --features F,..     cargo features passed through (bench-stream, panic-test, ...)
  --set KEY=VALUE     a bench/test option, repeatable: test-pwm-outputs, test-neopixel,
                      boot-marker, step-mirror, steps-per-tick-limit, allow-placeholder,
                      opt-level, size-budget-pct. The first five change the image and
                      enter its build hash (a printer config's bring-up refuses it);
                      opt-level also sets the cargo profile's (cargo --config)
  --board-dir DIR     printer-config mode: a directory searched for boards before the
                      config's own, ./boards and ../boards (repeatable, as kiseki-printer)
  --include-dir DIR   printer-config mode: a directory searched for `include` files not
                      found beside the including file (repeatable, as kiseki-printer)
  --out DIR           copy the ELF (and UF2) to DIR as <board>-<link>.elf
  --clippy            run clippy instead of build, same options
  --options-file PATH write the resolved options file to PATH (relative to the current
                      directory) and print the variables and cargo flags that build with
                      it; build nothing (fw/rust-analyzer.toml's view, fw/README.md)
  --print             print the resolved options and the cargo command; build nothing
                      (with --flash also the flash plan; with --elf the ELF's build hash
                      and whether it matches, no cargo command; nothing is touched)

flash (docs/user/05-flashing.md; probe-rs, katapult over USB and CAN, rp2040-rom):
  --flash             build (or take --elf), then write the image to the device and check
                      that it comes back under its id with the image's build hash. Refused
                      while a daemon owns the device, while it moves, while a driver
                      is enabled (without --force-release) and while its state is unknown
                      (without a confirmation or --accept-unknown-state). Heaters are not
                      checked: entering a bootloader cuts them in the firmware, probe-rs
                      leaves them as they are (turn a heater off first).
                      Before writing it reads the chip UID through the probe and compares
                      it with the UID the board reported; a mismatch refuses
  --flash-method M    probe-rs | katapult | rp2040-rom (default: from the board's bootloader
                      and link)
  --port TTY          the board's serial device (instead of finding it by its id)
  --usb-path PATH     rp2040-rom: an RP2040 already in its ROM bootloader (BOOT held at
                      plug-in) on this USB port path (1-1.3); written without an identity
                      check, which the come-back check makes afterwards
  --uf2-dir DIR       rp2040-rom fallback: write the UF2 file to the RP2040's boot drive
                      that you mounted at DIR (no read-back; the come-back check decides)
  --katapult-uuid U   katapult on CAN: a board already waiting in Katapult (blank or stuck),
                      named by its CAN UUID (12 hex digits, wire order); written without
                      an identity check, which the come-back check makes afterwards. Without
                      it the UUID is computed from the chip id the running image reports
  --can-interface IF  katapult on CAN: the interface (a board without a printer config;
                      with one it must be the config's)
  --probe VID:PID[:SN] the debug probe, when more than one is attached (every probe-rs
                      call of the run names the probe chosen, in full)
  --force-release     reset even though a driver is enabled (drivers release: an
                      unbraked Z drops; support it first). Does not cover an unknown state
  --allow-link-change flash although the board runs an image for another link kind (USB,
                      CAN, UART; the board then answers on the new link only)
  --force-firmware-change flash although the board runs an image for another CPU, flash
                      size or boot2, bootloader offset or board (allows a link change too).
                      The build hashes are compared first: a different config hash alone
                      is a notice. A board that runs an image from an older firmware
                      (before the build hash split, every board once) cannot be compared
                      and needs this flag once
  --accept-unknown-state flash although the board's state could not be read (drivers
                      release; an unbraked Z drops)
  --yes               answer the confirmation asked before the reset; when the board's
                      identity is not checked, only together with the flag that named
                      the target (--probe, --port, --usb-path, --uf2-dir, --katapult-uuid)
  --dead-board        the board need not answer on its link (blank or crashed image);
                      its state and identity are then unknown
  --run               build (or take --elf), run the probe-rs method's checks of --flash
                      (board state, chip UID through the probe; the same refusals and
                      flags: --probe, --port, --force-release, --accept-unknown-state,
                      --dead-board, --yes), then `probe-rs run` in the foreground: it
                      writes the image, resets and streams the defmt log until stopped.
                      No come-back check (use --flash for that). A board it cannot
                      reach on its link (a CAN or UART link; no device id and no
                      --port) needs --dead-board: state and identity unknown, asked on
                      a terminal (or --accept-unknown-state --probe ... --yes).
                      Ctrl-C stops it (exit 0). Not with --flash, --clippy or another
                      --flash-method; refused on the STM32H750
  --elf FILE          with --flash: flash this prebuilt ELF instead of building (on a printer
                      host without fw/ or cargo: the binary, configs/ and the ELF suffice).
                      The options are resolved from the config as for a build; before
                      anything is touched the build hash the ELF carries is compared with
                      the one they give (a different config hash: a notice; another link
                      kind or CPU, flash, bootloader or board: refused without the flags
                      above; an ELF from an older firmware: refused without
                      --force-firmware-change), then the flash runs as
                      above, refusals and come-back check included. --features and the
                      --set options that change the image (test-pwm-outputs, test-neopixel,
                      steps-per-tick-limit, step-mirror, boot-marker) are in the hash: give the
                      ones the ELF was built with

Every firmware image is built with this tool: a bare `cargo build` in fw/ fails at
once. The former per-option KISEKI_* variables and KISEKI_BUILD_OPTIONS may not be
set in the environment: the options come from the config and the flags."#;

/// Parse the arguments after the program name.
pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut input: Option<String> = None;
    let mut it = argv.iter().peekable();
    while let Some(arg) = it.next() {
        let Some(flag) = arg.strip_prefix("--") else {
            if input.replace(arg.clone()).is_some() {
                return Err(format!(
                    "more than one board: `{}` and `{arg}`",
                    input.unwrap_or_default()
                ));
            }
            continue;
        };
        let (name, inline) = match flag.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (flag, None),
        };
        let mut value = |what: &str| -> Result<String, String> {
            let (v, inline_value) = match inline.clone() {
                Some(v) => (v, true),
                None => match it.next() {
                    Some(v) => (v.clone(), false),
                    None => return Err(format!("--{name} needs a value ({what})")),
                },
            };
            if v.is_empty() {
                return Err(format!(
                    "--{name}: the value is empty ({what} expected); leave the flag out to use the default"
                ));
            }
            if !inline_value && v.starts_with("--") {
                return Err(format!(
                    "--{name} needs a value ({what}), but the next argument is the flag `{v}`"
                ));
            }
            Ok(v)
        };
        match name {
            "board" => {
                no_value(name, &inline)?;
                a.board_mode = true;
            }
            "clippy" => {
                no_value(name, &inline)?;
                a.clippy = true;
            }
            "print" => {
                no_value(name, &inline)?;
                a.print = true;
            }
            "device" => a.device = Some(value("a device name")?),
            "config-node" => a.config_nodes.push(value("KDL nodes, or @FILE")?),
            "flash" => {
                no_value(name, &inline)?;
                a.flash_mut();
                a.flash_on = true;
            }
            "flash-method" => {
                let v = value("probe-rs|katapult|rp2040-rom")?;
                if !["probe-rs", "katapult", "rp2040-rom"].contains(&v.as_str()) {
                    return Err(format!(
                        "--flash-method {v}: expected probe-rs, katapult or rp2040-rom"
                    ));
                }
                a.flash_mut().method = Some(v);
            }
            "port" => a.flash_mut().port = Some(value("a serial device")?),
            "probe" => a.flash_mut().probe = Some(value("VID:PID[:SERIAL]")?),
            "force-release" => {
                no_value(name, &inline)?;
                a.flash_mut().force_release = true;
            }
            "allow-link-change" => {
                no_value(name, &inline)?;
                a.flash_mut().allow_link_change = true;
            }
            "force-firmware-change" => {
                no_value(name, &inline)?;
                a.flash_mut().force_firmware_change = true;
            }
            "allow-firmware-mismatch" => {
                return Err(
                    "--allow-firmware-mismatch is a startup flag (kiseki-printer), not a flashing one: \
                     flashing an image for another link kind takes --allow-link-change, for another \
                     CPU, flash size, bootloader or board --force-firmware-change"
                        .into(),
                );
            }
            "yes" => {
                no_value(name, &inline)?;
                a.flash_mut().yes = true;
            }
            "dead-board" => {
                no_value(name, &inline)?;
                a.flash_mut().dead_board = true;
            }
            "accept-unknown-state" => {
                no_value(name, &inline)?;
                a.flash_mut().accept_unknown_state = true;
            }
            "usb-path" => a.flash_mut().usb_path = Some(value("a USB port path (1-1.3)")?),
            "uf2-dir" => a.flash_mut().uf2_dir = Some(value("a directory")?),
            "katapult-uuid" => {
                let v = value("12 hex digits")?;
                a.flash_mut().katapult_uuid = Some(kiseki_flash::katapult::can::parse_uuid(&v)?);
            }
            "can-interface" => a.flash_mut().can_interface = Some(value("a CAN interface (can0)")?),
            "elf" => a.elf = Some(value("a firmware ELF file")?),
            "run" => {
                no_value(name, &inline)?;
                a.flash_mut().run = true;
            }
            "options-file" => a.options_file = Some(value("a file to write")?),
            "uuid" | "flash-only" => {
                return Err(match name {
                    "uuid" => "--uuid does not exist: a board waiting in Katapult on CAN is named by --katapult-uuid".into(),
                    _ => "--flash-only does not exist: to flash an image built earlier (or on another machine) without building, give it with `--flash --elf FILE`; its build hash must be the one this config and device resolve to".to_string(),
                });
            }
            "out" => a.out = Some(value("a directory")?),
            "board-dir" => a.board_dirs.push(value("a directory")?),
            "include-dir" => a.include_dirs.push(value("a directory")?),
            "features" => {
                let v = value("a comma-separated list")?;
                for f in v.split(',').filter(|f| !f.is_empty()) {
                    check_feature(f, "--features")?;
                    a.features.push(f.to_string());
                }
            }
            "set" => {
                let v = value("KEY=VALUE")?;
                let Some((k, val)) = v.split_once('=') else {
                    return Err(format!("--set {v}: expected KEY=VALUE"));
                };
                let key = bench_key(k, val, "--set", "with --board: --config-node, see --help")?;
                a.add(key, val.to_string(), &format!("--set {k}"))?;
            }
            _ => {
                if let Some((_, node)) = REMOVED_FLAGS.iter().find(|(n, _)| *n == name) {
                    return Err(format!(
                        "--{name} is gone: say it in the config: {node} \
                         (with a printer config: edit the config; docs/board-mode-config-proposal.md)"
                    ));
                }
                return Err(format!(
                    "unknown option --{name}{}",
                    did_you_mean(name, KNOWN)
                ));
            }
        }
    }
    let run = a.flash.as_ref().is_some_and(|f| f.run);
    if a.flash.is_some() {
        if run && a.flash_on {
            return Err("--run flashes and runs: give one of --run and --flash".into());
        }
        if !a.flash_on && !run {
            return Err(
                "--flash-method, --port, --probe, --usb-path, --uf2-dir, --katapult-uuid, --can-interface, --force-release, --allow-link-change, --force-firmware-change, --accept-unknown-state, --yes and --dead-board belong to --flash (or --run)".into(),
            );
        }
        if a.clippy {
            return Err(if run {
                "--run and --clippy: clippy builds no image to run".into()
            } else {
                "--flash and --clippy: clippy builds no image to flash".into()
            });
        }
    }
    if a.options_file.is_some()
        && (a.print || a.clippy || a.flash.is_some() || a.out.is_some() || a.elf.is_some())
    {
        return Err(
            "--options-file writes the options file and builds nothing: --print, --clippy, --flash, --run, --out and --elf do not go with it"
                .into(),
        );
    }
    if a.elf.is_some() {
        if !a.flash_on && !run {
            return Err(
                "--elf names a prebuilt image to flash: give --flash with it (`--flash --elf FILE`, or `--run --elf FILE`)"
                    .into(),
            );
        }
        if a.out.is_some() {
            return Err("--elf builds nothing: --out has nothing to copy".into());
        }
    }
    a.input = input.ok_or(
        "nothing to build: give a printer config (`cargo build-fw configs/printers/<x>.kdl \
         --device <name>`) or a board (`cargo build-fw <board> --board`)",
    )?;
    if a.board_mode && a.device.is_some() {
        return Err(
            "--device belongs to printer-config mode; with --board there is no device".into(),
        );
    }
    if !a.board_mode && !a.config_nodes.is_empty() {
        return Err(
            "--config-node belongs to board mode; in printer-config mode edit the config or an include layer"
                .into(),
        );
    }
    if a.board_mode && !(a.board_dirs.is_empty() && a.include_dirs.is_empty()) {
        return Err(
            "--board-dir and --include-dir belong to printer-config mode; with --board give the board file itself"
                .into(),
        );
    }
    if !a.board_mode {
        let is_board_file = a.input.ends_with(kiseki_board::FILE_SUFFIX);
        // A file with a letters-only extension that is not `.kdl` (`.gcode`):
        // not a board id like `btt-skr-mini-e3-v3.0` either.
        let other_file = std::path::Path::new(&a.input)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphabetic()))
            && !is_board_file;
        if other_file && !a.input.ends_with(".kdl") {
            return Err(format!(
                "`{}` is not a printer config (expected a `.kdl` file: `cargo build-fw configs/printers/<x>.kdl --device <name>`)",
                a.input
            ));
        }
        if is_board_file || !a.input.ends_with(".kdl") {
            return Err(format!(
                "`{}` is a board, not a printer config: add `--board` to build the board itself, \
                 or give a printer config (`<printer>.kdl --device <name>`)",
                a.input
            ));
        }
    }
    Ok(a)
}

impl Args {
    fn flash_mut(&mut self) -> &mut FlashArgs {
        self.flash.get_or_insert_default()
    }

    fn add(&mut self, key: OptionKey, value: String, how: &str) -> Result<(), String> {
        if self.options.iter().any(|(k, _)| *k == key) {
            return Err(format!("{how}: `{}` is given twice", key.file_name()));
        }
        self.options.push((key, value));
        Ok(())
    }
}

/// A cargo feature given by `--features` (or a test config's `features`):
/// a plain name, never a chip feature. `how` names the source in the error.
pub fn check_feature(f: &str, how: &str) -> Result<(), String> {
    if f.is_empty()
        || !f
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("{how}: `{f}` is not a feature name"));
    }
    if is_chip_feature(f) {
        return Err(format!(
            "{how} {f}: chip features are chosen from the board's mcu; \
             to build another part give a board file for it"
        ));
    }
    Ok(())
}

/// The bench option `k` with value `val` (`--set k=val`, or a test config's
/// `set "k" val`): a bench key with a value. `how` names the source,
/// `firmware_hint` where a firmware option goes instead.
pub fn bench_key(k: &str, val: &str, how: &str, firmware_hint: &str) -> Result<OptionKey, String> {
    let Some(key) = OptionKey::ALL.iter().find(|o| o.file_name() == k) else {
        if let Some((_, _, why)) = kiseki_board::build_options::REMOVED
            .iter()
            .find(|r| r.0 == k)
        {
            return Err(format!("{how} {k}: was removed, {why}"));
        }
        let names: Vec<&str> = bench_keys().map(OptionKey::file_name).collect();
        return Err(format!(
            "{how} {k}: not an option (bench options: {})",
            names.join(", ")
        ));
    };
    if !key.is_bench() {
        return Err(format!(
            "{how} {k}: `{k}` is a firmware option, not a bench option; it comes from the config \
             ({firmware_hint})"
        ));
    }
    if val.is_empty() {
        return Err(format!(
            "{how} {k}=: the value is empty; leave the option out to use the default"
        ));
    }
    Ok(*key)
}

/// A chip feature of a firmware crate (the tool selects it from the board).
fn is_chip_feature(f: &str) -> bool {
    f.starts_with("stm32")
        || f == "rp2040"
        || kiseki_board::build_target::BUILD_TARGETS
            .iter()
            .any(|t| t.feature == f)
}

fn bench_keys() -> impl Iterator<Item = OptionKey> {
    OptionKey::ALL.iter().copied().filter(|k| k.is_bench())
}

fn no_value(name: &str, inline: &Option<String>) -> Result<(), String> {
    match inline {
        Some(_) => Err(format!("--{name} takes no value")),
        None => Ok(()),
    }
}

fn did_you_mean(name: &str, names: &[&str]) -> String {
    let best = names
        .iter()
        .map(|n| (distance(name, n), n))
        .filter(|(d, n)| *d <= 2 || n.starts_with(name) || name.starts_with(**n))
        .min_by_key(|(d, _)| *d);
    match best {
        Some((_, n)) => format!(" (did you mean --{n}?)"),
        None => " (see --help)".to_string(),
    }
}

/// Edit distance (insert, delete, replace) of two short words.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}
