// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The command line: one subcommand, then what to build and the flags of
//! that subcommand (`cargo fw` in a checkout, `ks-fw` in a release
//! package). What to build is named by one of three flags (K-775), never
//! by a positional argument:
//!
//! ```text
//! ks-fw build|flash|plan|clippy|debug-run [--config <printer.kdl>] [--device <name>] [flags]
//! ks-fw build|flash|plan|clippy|debug-run --board <board.board.kdl | board-id> [--config-node KDL].. [flags]
//! ks-fw build|flash|plan|clippy|debug-run --test-config <test-config.kdl> [flags]
//! ks-fw options-file <INPUT flags> <PATH>
//! ks-fw source-id [--files]
//! ks-fw build-request [--config <printer.kdl>] [--device <name>] --out <request.zip>
//! ks-fw build <request.zip> --out <images.zip>
//! ks-fw build --printer <http://host[:port]> [--token TOKEN|PASSWORD] [--out <images.zip>]
//! ks-fw import <images.zip> [--origin TEXT]
//! ks-fw build --use-remote-builder [--config <printer.kdl>] [--device <name>] [--listen-port N]
//! ks-fw remote-builder --printer <host[:port]>
//! ```
//!
//! A request zip is the one positional `build` takes, recognised by its
//! content (a zip whose first entry is the request manifest,
//! [`crate::bundle`]), never by its name.
//!
//! Without `--config` the printer config is looked up as `ks-printer`
//! does (`kiseki_config::lookup`).
//!
//! The help lists `build` and `flash`; `plan`, `clippy`, `options-file`
//! and `debug-run` are developer commands, hidden from it (K-762). The
//! former names `print` and `run` are refused with the new one.

use kiseki_board::build_options::OptionKey;

/// The generic firmware-option flags of the first board mode, removed
/// (user decision 2026-12-02): each
/// is refused with the `--config-node` that says the same. The table lives
/// in `kiseki-board`, which refuses the former option variables with it.
pub use kiseki_board::build_options::FORMER_FLAGS as REMOVED_FLAGS;

/// The parsed command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// What `--config` (printer-config mode; empty when not given, then
    /// [`Args::resolve_config`] fills it from the default lookup), `--board`
    /// (a board file path or board id) or `--test-config` names.
    pub input: String,
    /// `--board`: generic mode.
    pub board_mode: bool,
    /// `--test-config`: test config mode.
    pub test_mode: bool,
    /// `--device NAME` (printer-config mode).
    pub device: Option<String>,
    /// Bench options set by `--set`, in the order given.
    pub options: Vec<(OptionKey, String)>,
    /// `--config-node` values (board mode), in the order given: KDL text, or
    /// `@file` (relative to the caller's directory).
    pub config_nodes: Vec<String>,
    /// `--board-dir DIR` (printer-config mode, repeatable): directories
    /// searched for boards before the config's own, the order `ks-printer`
    /// uses.
    pub board_dirs: Vec<String>,
    /// `--include-dir DIR` (printer-config mode, repeatable).
    pub include_dirs: Vec<String>,
    /// Extra cargo features (`--features`).
    pub features: Vec<String>,
    /// `--out DIR`.
    pub out: Option<String>,
    /// `clippy`.
    pub clippy: bool,
    /// Build nothing, describe: `plan`, or `--dry-run` of `flash`/`debug-run`.
    pub print: bool,
    /// The flash step's flags (`flash` and `debug-run`).
    pub flash: Option<FlashArgs>,
    /// `--elf FILE` (`flash`, `debug-run`): flash this prebuilt image instead of
    /// building one (relative to the caller's directory).
    pub elf: Option<String>,
    /// `--force-rebuild` (`flash`, `debug-run`): build even when a saved image of
    /// this build is there (release package, `crate::saved`).
    pub force_rebuild: bool,
    /// `options-file PATH`: write the resolved options there, build nothing.
    pub options_file: Option<String>,
    /// A test config's body (board mode): its path, and its text with the
    /// `test-build` header blanked; one config layer before `config_nodes`
    /// (set by [`crate::testcfg`], never by the command line).
    pub test_layer: Option<(std::path::PathBuf, String)>,
    /// Firmware built on another machine
    ///.
    pub remote: Option<Remote>,
    /// `backup --out NAME.bin`: read the board's firmware through Katapult
    /// into NAME.bin and NAME.backup.kdl (relative to the caller's
    /// directory); `--out DIR/`: every device's (or `--device`'s) into
    /// DIR/<device>.bin. The board selection is in `flash`.
    pub backup: Option<String>,
    /// `restore FILE`: write the backup pair FILE names (NAME.bin or
    /// NAME.backup.kdl, relative to the caller's directory) through
    /// Katapult; a directory: each device's DIR/<device>.bin; empty (no
    /// FILE): each device's newest automatic backup. The board selection is
    /// in `flash`.
    pub restore: Option<String>,
}

/// The commands of a firmware built on another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remote {
    /// `build-request`: every device's request written to `out` (a file),
    /// from the printer config the input flags name.
    Request,
    /// `build <request zip>`: the zip's path (as given); `out` names the
    /// images zip.
    Build(String),
    /// `build --printer URL`: the request fetched from a printer daemon,
    /// built as [`Remote::Build`] builds it, the images zip uploaded
    /// (`out`: a copy kept there).
    Printer {
        /// `--printer`, as given.
        url: String,
        /// `--token`: the API token or password as given (`None`: the
        /// environment's `KISEKI_TOKEN`, if any).
        token: Option<String>,
    },
    /// `build --use-remote-builder [--listen-port N]`: the request of the printer
    /// config the input flags name, served to a `remote-builder` on the
    /// LAN, its images imported ([`crate::listen`]).
    Listen {
        /// The port to listen on (0.0.0.0).
        port: u16,
    },
    /// `remote-builder --printer HOST[:PORT]`: poll the printer for a
    /// request, build it, upload the images, again until stopped.
    Builder {
        /// `--printer`, as given.
        printer: String,
        /// Between two polls, milliseconds.
        poll_ms: u64,
    },
    /// `import <images zip> [--origin TEXT]`.
    Import {
        /// The zip's path (as given).
        file: String,
        /// `--origin`: an `info origin` line on each stored key.
        origin: Option<String>,
    },
}

/// The flags of the flash step (`docs/user/05-flashing.md`).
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
    /// The `debug-run` subcommand: the probe-rs pre-flight, then `probe-rs run`.
    pub run: bool,
    /// `--no-backup`: no backup of a board that does not run Kiseki.
    pub no_backup: bool,
    /// `--backup-dir DIR` (as given).
    pub backup_dir: Option<String>,
    /// `--klipper-baud BAUD`: Klipper's rate on a UART.
    pub klipper_baud: Option<u32>,
    /// Where the automatic backup goes, resolved from `--backup-dir`, the
    /// config's directory or the data directory (`None` for `--no-backup`,
    /// `debug-run` and `backup`).
    pub auto_backup: Option<kiseki_flash::AutoBackup>,
}

/// The command line as clap sees it (`cargo fw --help`); [`parse`] turns it
/// into [`Args`] and refuses the combinations that do not go together.
#[derive(clap::Parser, Debug)]
#[command(
    name = "ks-fw",
    bin_name = "cargo fw",
    version,
    about = "Build (and flash) a firmware image: from a printer config, a board, or a test config",
    long_about = LONG_ABOUT,
    after_help = AFTER_HELP,
    after_long_help = AFTER_LONG_HELP,
    max_term_width = 100,
    subcommand_required = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// The subcommands.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Build the image (of a printer config without --device: every device's).
    ///
    /// A printer config without --device: every device of the config in turn
    /// (one included), each saved as <board>-<device>-<build hash>.elf (and
    /// .uf2) with its .key, in --out DIR when given, else in a release
    /// package under $KISEKI_DATA/firmware-builds/<YYYYMMDD>-<release id>/;
    /// in a checkout --out is required. A simulated device is skipped; a failed device stops the
    /// rest. With --device, a board or a test config: one image.
    Build(BuildCmd),
    /// Build (or take --elf, or a saved image), write it to the device and
    /// check that it comes back under its id with the image's build hash
    /// (of a printer config without --device: every device's).
    ///
    /// A printer config without --device and more than one device: every
    /// image is built first and saved as `build` without --device saves it
    /// (--out DIR, required in a checkout, else $KISEKI_DATA/firmware-builds/), then
    /// every device is checked up to its confirmation before the first is
    /// written, then each is flashed in turn, CAN devices first and the
    /// board providing their CAN interface last, with its own
    /// confirmation and refusals; the first failure stops the rest. --yes,
    /// --force-release, --accept-unknown-state and --can-interface then
    /// apply to every device; --elf, --port, --probe, --usb-path,
    /// --uf2-dir, --katapult-uuid, --dead-board, --force-firmware-change,
    /// --allow-link-change and --flash-method are for one board and need
    /// --device.
    ///
    /// Refused while a daemon owns the device, while it moves, while a driver
    /// is enabled (without --force-release) and while its state is unknown
    /// (without a confirmation or --accept-unknown-state). Heaters are not
    /// checked: entering a bootloader cuts them in the firmware, probe-rs
    /// leaves them as they are (turn a heater off first). Before writing it
    /// reads the chip UID through the probe and compares it with the UID the
    /// board reported; a mismatch refuses.
    #[command(after_long_help = SAVED_HELP)]
    Flash(FlashCmd),
    /// Read a board's firmware through Katapult into NAME.bin and
    /// NAME.backup.kdl; nothing is written to the board.
    ///
    /// The board is selected and entered into Katapult as `flash` does it
    /// (--config and --device, or --board; --port for a board already
    /// waiting in Katapult or running other firmware on its own USB,
    /// --katapult-uuid on CAN), with the same refusals, locks and
    /// confirmations; the board is reset out of whatever it runs. Every
    /// block from Katapult's application start to the board file's flash
    /// end is read (never past it), then COMPLETE starts the firmware again
    /// and the board is checked to run what it ran. NAME.bin holds the raw
    /// bytes from the application start, without trailing all-0xFF blocks;
    /// NAME.backup.kdl what was read, from which board, and its sha256. A
    /// read that ends early writes NAME.partial.bin and
    /// NAME.partial.backup.kdl. An existing file is overwritten only after
    /// a question on a terminal, or with --yes. Nothing is built.
    ///
    /// --out DIR/ with a printer config and no --device: every device in
    /// one run, each checked before the first is read, the CAN devices
    /// first and the board providing their CAN interface last; existing
    /// files are named in one question (or --yes).
    Backup(BackupCmd),
    /// Write a backup (NAME.bin and NAME.backup.kdl) back to its board
    /// through Katapult.
    ///
    /// FILE is either file of the pair; the other must be beside it. A
    /// missing partner, a partial backup, or a raw file whose length or
    /// sha256 differs from its record is refused before anything is
    /// touched, and so is a board of another chip family, application start
    /// or link kind, or an image that does not fit its flash. The board is
    /// selected and entered into Katapult as `flash` does it (--config and
    /// --device, or --board; --port for a board already waiting in Katapult
    /// or running other firmware on its own USB, --katapult-uuid on CAN),
    /// with the same refusals, locks and confirmations. The board's identity
    /// is checked against the record where its link shows it (the chip id
    /// of a board running Kiseki, the USB serial numbers, the Katapult CAN
    /// UUID). Every block of the backup is written, all-0xFF ones included,
    /// read back, and its sha256 compared with the record before COMPLETE;
    /// flash past it is left as it is. Then the board is checked to run
    /// what the backup holds. Nothing is built.
    ///
    /// With a printer config and no --device, a directory of <device>.bin
    /// pairs, or without FILE each device's newest automatic backup (from
    /// `flash`): the pairs are listed before one question (or --yes), a
    /// device without one is skipped, every device is checked before the
    /// first is written, the CAN devices first and the board providing
    /// their CAN interface last.
    Restore(RestoreCmd),
    /// Build (or take --elf, or a saved image), run the probe-rs checks of
    /// `flash`, then `probe-rs run` in the foreground (defmt log until
    /// stopped).
    ///
    /// The checks are the board state and the chip UID through the probe,
    /// with the same refusals and flags as `flash`. `probe-rs run` writes the
    /// image, resets and streams the defmt log until stopped. No come-back
    /// check (use `flash` for that). A board it cannot reach on its link (a
    /// CAN or UART link; no device id and no --port) needs --dead-board:
    /// state and identity unknown, asked on a terminal (or
    /// --accept-unknown-state --probe ... --yes). Ctrl-C stops it (exit 0).
    /// Refused on the STM32H750.
    #[command(after_long_help = SAVED_HELP, hide = true)]
    DebugRun(RunCmd),
    /// Print the resolved options and the cargo command; build nothing.
    #[command(hide = true)]
    Plan(PlanCmd),
    /// Run clippy instead of build, with the same options.
    #[command(hide = true)]
    Clippy(PlanCmd),
    /// Write the resolved options file to PATH and print the variables and
    /// cargo flags that build with it; build nothing.
    ///
    /// PATH is relative to the current directory (fw/rust-analyzer.toml's
    /// view, fw/README.md).
    #[command(hide = true)]
    OptionsFile(OptionsFileCmd),
    /// Write a build request for another machine: every device's build
    /// inputs and board files in one zip (plans only, no cargo).
    ///
    /// For a printer that cannot build Rust: copy the zip to a machine with
    /// Rust and a ks-fw of the same firmware source, run `ks-fw build
    /// <request.zip> --out images.zip` there, copy that back and run `ks-fw
    /// import images.zip` here; then `ks-fw flash` uses the imported images.
    /// Every device of the config (--device narrows it); a simulated device
    /// is skipped.
    BuildRequest(BuildRequestCmd),
    /// Store the images of an images zip (`ks-fw build <request.zip>` on
    /// another machine) under $KISEKI_DATA/firmware-builds/ for this
    /// package's `flash`.
    ///
    /// Every image is checked first: its firmware source is this package's,
    /// its files are the ones its key names, its ELF carries the build hash
    /// its key names. One line per image, `stored: <name>` or `refused:
    /// <name>: <why>`; exit 1 when any was refused. The printer config is
    /// not read: `flash` decides whether an image is the config's.
    Import(ImportCmd),
    /// Build for a printer waiting with `ks-fw build --use-remote-builder`:
    /// poll it, build its request here, upload the images; again until
    /// stopped.
    ///
    /// Asks HOST every 5 s for a build request (nothing listening there is
    /// the quiet idle state). A request is built as `ks-fw build
    /// <request.zip>` builds it: its firmware source must be this ks-fw's
    /// (refused before cargo otherwise) and every device of it is built;
    /// then the images are uploaded once, or the failure is sent to the
    /// printer, which prints it. Then the next request is waited for. No
    /// authentication: the LAN is trusted. Ctrl-C stops it.
    RemoteBuilder(RemoteBuilderCmd),
    /// Print the firmware source id: SHA-256 of fw/, the crates it uses and
    /// the root Cargo.toml of the tree this ks-fw builds from.
    ///
    /// Saved images are keyed on it (`flash --help`): two machines with the
    /// same id build the same firmware from the same config. Build output
    /// (fw/target, fw/target-*, fw/*.bin), fw/vendor and *.rs.bk are left
    /// out. With --files, one `<sha256> <path>` line per file follows, to
    /// compare two machines with diff.
    SourceId(SourceIdCmd),
}

/// `build-request`.
#[derive(clap::Args, Debug)]
pub struct BuildRequestCmd {
    /// What to build (printer-config mode).
    #[command(flatten)]
    pub input: InputArgs,
    /// No positional INPUT.
    #[command(flatten)]
    pub stray: Stray,
    /// The request zip to write.
    #[arg(long, value_name = "FILE", value_parser = non_empty(), required = true, help_heading = "Build")]
    pub out: Option<String>,
}

/// `remote-builder`.
#[derive(clap::Args, Debug)]
pub struct RemoteBuilderCmd {
    /// The printer waiting with `ks-fw build --use-remote-builder`:
    /// HOST[:PORT] (port 8781 when left out; http:// may be given).
    #[arg(long, value_name = "HOST[:PORT]", value_parser = non_empty())]
    pub printer: String,
    /// Between two polls, milliseconds (tests).
    #[arg(long = "poll-interval-ms", value_name = "MS", default_value_t = 5000, value_parser = clap::value_parser!(u64).range(10..=600_000), hide = true)]
    pub poll_interval_ms: u64,
}

/// `import`.
#[derive(clap::Args, Debug)]
pub struct ImportCmd {
    /// The images zip (`ks-fw build <request.zip> --out FILE` on another
    /// machine).
    #[arg(value_name = "FILE", value_parser = non_empty())]
    pub file: String,
    /// Where the images came from: kept as an `info origin` line of each
    /// stored key and shown by `flash` (the daemon passes it).
    #[arg(long, value_name = "TEXT", value_parser = non_empty())]
    pub origin: Option<String>,
}

/// `source-id`.
#[derive(clap::Args, Debug)]
pub struct SourceIdCmd {
    /// Also print one `<sha256> <path>` line per file of the source.
    #[arg(long)]
    pub files: bool,
}

/// What to build and what selects and changes the config: every subcommand's.
#[derive(clap::Args, Debug)]
pub struct InputArgs {
    /// The printer config to build from (<printer>.kdl).
    ///
    /// Without it: $KISEKI_CONFIG, then $XDG_CONFIG_HOME/kiseki/printer.kdl
    /// (~/.config when unset), as ks-printer finds it.
    #[arg(long, value_name = "FILE", value_parser = non_empty(), conflicts_with_all = ["board", "test_config"], help_heading = "Printer-config mode")]
    pub config: Option<String>,

    /// The device of the printer config to build.
    ///
    /// Without it build, plan, clippy and flash cover every device of the
    /// config; debug-run and options-file need it unless the config has
    /// exactly one.
    #[arg(long, value_name = "NAME", value_parser = non_empty(), help_heading = "Printer-config mode")]
    pub device: Option<String>,
    /// A directory searched for boards before the config's own, ./boards,
    /// ../boards and the configs/boards of the release package or deploy
    /// this program is in (repeatable, the order ks-printer uses).
    #[arg(long = "board-dir", value_name = "DIR", value_parser = non_empty(), help_heading = "Printer-config mode")]
    pub board_dirs: Vec<String>,
    /// A directory searched for `include` files not found beside the
    /// including file, before the configs/ of the release package or deploy
    /// this program is in (repeatable, as ks-printer).
    #[arg(long = "include-dir", value_name = "DIR", value_parser = non_empty(), help_heading = "Printer-config mode")]
    pub include_dirs: Vec<String>,

    /// Build the board itself: a board file or board id, built with an in-memory config of
    /// one device `main` on its first link.
    #[arg(long, value_name = "FILE|ID", value_parser = non_empty(), conflicts_with_all = ["config", "test_config"], help_heading = "Board mode")]
    pub board: Option<String>,

    /// Build a test config (fw/test-configs/<x>.kdl).
    ///
    /// Its first node, `test-build`, names a board or a printer config and
    /// device; the file names everything else itself.
    #[arg(long = "test-config", value_name = "FILE", value_parser = non_empty(), conflicts_with_all = ["config", "board"], help_heading = "Test-config mode")]
    pub test_config: Option<String>,

    /// Config nodes added to the board's config (repeatable, in order; @FILE reads them from a file).
    ///
    /// Device children (link, jumper, bootloader, flash-kib, heat-without-watchdog, firmware,
    /// ...) go into `device "main"`, other nodes are top-level. Each is merged on the config
    /// so far as an included file is (a second `firmware { ... }` adds to the first; a leaf
    /// such as `link` replaces the earlier one); `remove <type> [<name>]` takes one out.
    /// `plan` shows the config made. Examples:
    ///   --config-node 'link "usb" id="eddy"'
    ///   --config-node 'firmware { step-output "precise-ring"; watchdog #false }'
    ///   --config-node 'i2c-bus "b" scl="main:EXP1.4" sda="main:EXP1.5"'
    ///   --config-node 'eddy-probe "p" bus="b" {}'
    ///   --config-node 'spi-bus "s" from="main:SPI2-BUS"'
    ///   --config-node 'accelerometer "a" from="main:ADXL345" bus="s"'
    #[arg(long = "config-node", value_name = "KDL", value_parser = non_empty(), help_heading = "Board mode", verbatim_doc_comment)]
    pub config_nodes: Vec<String>,

    /// Cargo features passed through (bench-stream, panic-test, ...),
    /// comma-separated or repeated.
    #[arg(
        long,
        value_name = "F,..",
        value_delimiter = ',',
        help_heading = "Build"
    )]
    pub features: Vec<String>,
    /// A bench or test option, repeatable.
    ///
    /// Keys: test-pwm-outputs, test-neopixel, boot-marker, step-mirror,
    /// steps-per-tick-limit, motors-only, allow-placeholder, opt-level,
    /// size-budget-pct. The first six change the image and enter its build hash (a printer
    /// config's bring-up refuses it); opt-level also sets the cargo
    /// profile's (cargo --config).
    #[arg(long, value_name = "KEY=VALUE", value_parser = non_empty(), help_heading = "Build")]
    pub set: Vec<String>,
}

/// A positional argument no subcommand takes any more (K-775): refused by
/// [`parse`] with the flag that says it now.
#[derive(clap::Args, Debug)]
pub struct Stray {
    /// Refused.
    #[arg(value_name = "INPUT", hide = true)]
    pub stray: Vec<String>,
}

/// `build`.
#[derive(clap::Args, Debug)]
pub struct BuildCmd {
    /// What to build, mode and build flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// No positional INPUT.
    #[command(flatten)]
    pub stray: Stray,
    /// Where the image goes besides cargo's target directory (a request zip:
    /// the images zip to write, a FILE; --printer: a copy of the zip
    /// uploaded).
    ///
    /// With --device: the ELF (and UF2) copied to DIR as
    /// <config>-<device>.elf (board mode: <board>-<link>.elf; a test config
    /// as the mode it names). A printer
    /// config without --device: every device's image saved in DIR as
    /// <board>-<device>-<build hash>.elf with its .key (in a release package
    /// then nothing under $KISEKI_DATA/firmware-builds/); required in a
    /// checkout.
    #[arg(long, value_name = "DIR", value_parser = non_empty(), help_heading = "Build")]
    pub out: Option<String>,
    /// Build for the printer daemon at URL: fetch its build request, build
    /// every device here, upload the images (http://HOST[:PORT], port 8780
    /// when left out).
    ///
    /// The daemon's printer config is the one built; nothing else names
    /// what to build. The request's firmware source must be this ks-fw's
    /// (refused before cargo otherwise); if any device fails nothing is
    /// uploaded. Then one upload, and the daemon's `ks-fw import` result
    /// per image. No TLS: for a daemon bound to loopback, `ssh -L` and
    /// http://localhost:PORT.
    #[arg(long, value_name = "URL", value_parser = non_empty(), help_heading = "Another machine")]
    pub printer: Option<String>,
    /// --printer: the daemon's API token or password (a daemon port that
    /// needs one; default: $KISEKI_TOKEN, which keeps it out of the process
    /// list). A password is hashed before it is sent; 64 hex characters go
    /// as a token. An empty value sends none, even with $KISEKI_TOKEN set
    /// (as in ks and ks-moonraker).
    #[arg(
        long,
        value_name = "TOKEN|PASSWORD",
        requires = "printer",
        help_heading = "Another machine"
    )]
    pub token: Option<String>,
    /// Build on another machine of the LAN: make the build request of the
    /// printer config (as build-request, no cargo), wait for `ks-fw
    /// remote-builder --printer THIS-HOST` there, store the images it
    /// sends (as import).
    ///
    /// Listens on 0.0.0.0, port 8781 (--listen-port), only while it runs, with
    /// the paths of the daemon's firmware upload: `ks-fw build --printer
    /// http://THIS-HOST:8781` works too. No authentication: the LAN is
    /// trusted; each builder's address is printed. Ends when the images
    /// are stored (exit 0; 1 when any was refused) or the builder reports
    /// a failed build (exit 1). Release package only. Ctrl-C stops it.
    #[arg(long = "use-remote-builder", conflicts_with_all = ["printer", "token"], help_heading = "Another machine")]
    pub use_remote_builder: bool,
    /// --use-remote-builder: the port to listen on.
    #[arg(
        long = "listen-port",
        value_name = "N",
        requires = "use_remote_builder",
        help_heading = "Another machine"
    )]
    pub listen_port: Option<u16>,
}

/// `plan` and `clippy`.
#[derive(clap::Args, Debug)]
pub struct PlanCmd {
    /// What to build, mode and build flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// No positional INPUT.
    #[command(flatten)]
    pub stray: Stray,
}

/// `options-file`.
#[derive(clap::Args, Debug)]
pub struct OptionsFileCmd {
    /// Where to write the options file.
    #[arg(value_name = "PATH", value_parser = non_empty())]
    pub path: String,
    /// What to build, mode and build flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// A second positional: the former INPUT before PATH, refused.
    #[arg(value_name = "PATH", hide = true)]
    pub stray: Vec<String>,
}

/// The flags `flash` and `debug-run` share.
#[derive(clap::Args, Debug)]
pub struct DeviceArgs {
    /// Print the build plan and the flash plan; build and touch nothing.
    ///
    /// With --elf the ELF's build hash and whether it matches (no cargo
    /// command); in a release package whether a saved image would be used.
    #[arg(long = "dry-run", help_heading = "Flash")]
    pub dry_run: bool,
    /// This prebuilt ELF instead of building.
    ///
    /// Without it, flash in a deploy (scripts/deploy.sh) offers the deploy's
    /// own image of the device (without --device: every device's). On a
    /// printer host without the firmware source or cargo the binary,
    /// configs/ and the ELF suffice. The options are resolved from the
    /// config as for a build; before anything is touched the build hash
    /// the ELF carries is compared with the one they give (a different config hash: a notice; another
    /// link kind or CPU, flash, bootloader or board: refused without the
    /// flags below; an ELF from an older firmware: refused without
    /// --force-firmware-change), then the flash runs as usual, refusals and
    /// come-back check included. --features and the --set options that
    /// change the image (test-pwm-outputs, test-neopixel,
    /// steps-per-tick-limit, step-mirror, boot-marker, motors-only) are in
    /// the hash: give
    /// the ones the ELF was built with.
    #[arg(long, value_name = "FILE", value_parser = non_empty(), conflicts_with_all = ["out", "force_rebuild"], help_heading = "Flash")]
    pub elf: Option<String>,
    /// Build even when a saved image of this build is there (release
    /// package), and save the new one in its place.
    #[arg(long = "force-rebuild", help_heading = "Flash")]
    pub force_rebuild: bool,
    /// Copy the ELF (and UF2) to DIR as <config>-<device>.elf (board mode:
    /// <board>-<link>.elf).
    ///
    /// `flash` of a printer config without --device: every device's image
    /// saved in DIR as `build` without --device saves it, and flashed from
    /// there (required in a checkout).
    #[arg(long, value_name = "DIR", value_parser = non_empty(), help_heading = "Build")]
    pub out: Option<String>,
    /// The board's serial device (instead of finding it by its id).
    #[arg(long, value_name = "TTY", value_parser = non_empty(), help_heading = "Flash")]
    pub port: Option<String>,
    /// The debug probe, when more than one is attached (every probe-rs call
    /// of the run names the probe chosen, in full).
    #[arg(long, value_name = "VID:PID[:SN]", value_parser = non_empty(), help_heading = "Flash")]
    pub probe: Option<String>,
    /// Reset even though a driver is enabled (drivers release: an unbraked Z
    /// drops; support it first). Does not cover an unknown state.
    ///
    /// `flash` without --device: every board's drivers, the toolhead's too.
    #[arg(long = "force-release", help_heading = "Flash")]
    pub force_release: bool,
    /// Flash although the board runs an image for another link kind (USB,
    /// CAN, UART; the board then answers on the new link only).
    #[arg(long = "allow-link-change", help_heading = "Flash")]
    pub allow_link_change: bool,
    /// Flash although the board runs an image for another CPU, flash size or
    /// boot2, bootloader offset or board (allows a link change too).
    ///
    /// The build hashes are compared first: a different config hash alone is
    /// a notice. A board that runs an image from an older firmware (before
    /// the build hash split) cannot be compared and needs this flag once.
    #[arg(long = "force-firmware-change", help_heading = "Flash")]
    pub force_firmware_change: bool,
    /// Flash although the board's state could not be read (drivers release;
    /// an unbraked Z drops).
    ///
    /// `flash` without --device: every board whose state cannot be read.
    #[arg(long = "accept-unknown-state", help_heading = "Flash")]
    pub accept_unknown_state: bool,
    /// Answer the confirmation asked before the reset.
    ///
    /// When the board's identity is not checked, only together with the flag
    /// that named the target (--probe, --port, --usb-path, --uf2-dir,
    /// --katapult-uuid).
    ///
    /// `flash` without --device: every checked board is reset with no
    /// question, one after another.
    #[arg(long, help_heading = "Flash")]
    pub yes: bool,
    /// The board need not answer on its link (blank or crashed image); its
    /// state and identity are then unknown.
    #[arg(long = "dead-board", help_heading = "Flash")]
    pub dead_board: bool,
}

/// `debug-run`.
#[derive(clap::Args, Debug)]
pub struct RunCmd {
    /// What to build, mode and build flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// No positional INPUT.
    #[command(flatten)]
    pub stray: Stray,
    /// The flags `flash` and `debug-run` share.
    #[command(flatten)]
    pub device: DeviceArgs,
}

/// `backup`.
#[derive(clap::Args, Debug)]
pub struct BackupCmd {
    /// What the board is, mode and config flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// No positional INPUT.
    #[command(flatten)]
    pub stray: Stray,
    /// The raw file to write, NAME.bin; the record goes beside it as
    /// NAME.backup.kdl. DIR/ (ending in /): each device of the config
    /// without --device (or the one --device names) into DIR/<device>.bin,
    /// the directory created when missing.
    #[arg(long, value_name = "NAME.bin|DIR/", value_parser = non_empty(), required = true, help_heading = "Backup")]
    pub out: String,
    /// Print the backup plan; touch nothing.
    #[arg(long = "dry-run", help_heading = "Backup")]
    pub dry_run: bool,
    /// The board's serial device: a Katapult waiting there, a board
    /// running other firmware on its own USB (the 1200-baud touch), or the
    /// Kiseki device (instead of finding it by its id).
    #[arg(long, value_name = "TTY", value_parser = non_empty(), help_heading = "Backup")]
    pub port: Option<String>,
    /// On CAN: a board waiting in Katapult, or running Klipper with no
    /// host attached, named by its CAN UUID (12 hex digits, wire order).
    #[arg(long = "katapult-uuid", value_name = "UUID", value_parser = kiseki_flash::katapult::can::parse_uuid, help_heading = "Backup")]
    pub katapult_uuid: Option<[u8; 6]>,
    /// On CAN: the interface (a board without a printer config; with one
    /// it must be the config's).
    #[arg(long = "can-interface", value_name = "IF", value_parser = non_empty(), help_heading = "Backup")]
    pub can_interface: Option<String>,
    /// Reset even though a driver is enabled (drivers release: an unbraked
    /// Z drops; support it first).
    #[arg(long = "force-release", help_heading = "Backup")]
    pub force_release: bool,
    /// Go on although the board's state could not be read (drivers
    /// release; an unbraked Z drops).
    #[arg(long = "accept-unknown-state", help_heading = "Backup")]
    pub accept_unknown_state: bool,
    /// On a UART: the rate of a board running Klipper there (default: the
    /// link's baud=).
    #[arg(long = "klipper-baud", value_name = "BAUD", value_parser = clap::value_parser!(u32).range(1..), help_heading = "Backup")]
    pub klipper_baud: Option<u32>,
    /// Answer the confirmation before the reset (with --port or
    /// --katapult-uuid when the identity is not checked), and overwrite
    /// existing backup files without asking.
    #[arg(long, help_heading = "Backup")]
    pub yes: bool,
}

/// `restore`.
#[derive(clap::Args, Debug)]
pub struct RestoreCmd {
    /// What the board is, mode and config flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// The backup to write: NAME.bin or NAME.backup.kdl; or a directory
    /// holding <device>.bin pairs. Without it (a printer config): each
    /// device's newest automatic backup in the config's backup directory.
    #[arg(value_name = "FILE|DIR", value_parser = non_empty())]
    pub file: Option<String>,
    /// Without FILE: the directory of the automatic backups (default as
    /// `flash --backup-dir`: <config dir>/<config name>/backups/).
    #[arg(long = "backup-dir", value_name = "DIR", value_parser = non_empty(), help_heading = "Restore")]
    pub backup_dir: Option<String>,
    /// Print the restore plan; touch nothing.
    #[arg(long = "dry-run", help_heading = "Restore")]
    pub dry_run: bool,
    /// The board's serial device: a Katapult waiting there, a board
    /// running other firmware on its own USB (the 1200-baud touch), or the
    /// Kiseki device (instead of finding it by its id).
    #[arg(long, value_name = "TTY", value_parser = non_empty(), help_heading = "Restore")]
    pub port: Option<String>,
    /// On CAN: a board waiting in Katapult, or running Klipper with no
    /// host attached, named by its CAN UUID (12 hex digits, wire order).
    #[arg(long = "katapult-uuid", value_name = "UUID", value_parser = kiseki_flash::katapult::can::parse_uuid, help_heading = "Restore")]
    pub katapult_uuid: Option<[u8; 6]>,
    /// On CAN: the interface (a board without a printer config; with one
    /// it must be the config's).
    #[arg(long = "can-interface", value_name = "IF", value_parser = non_empty(), help_heading = "Restore")]
    pub can_interface: Option<String>,
    /// Reset even though a driver is enabled (drivers release: an unbraked
    /// Z drops; support it first).
    #[arg(long = "force-release", help_heading = "Restore")]
    pub force_release: bool,
    /// Go on although the board's state could not be read (drivers
    /// release; an unbraked Z drops).
    #[arg(long = "accept-unknown-state", help_heading = "Restore")]
    pub accept_unknown_state: bool,
    /// On a UART: the rate of a board running Klipper there, and of the
    /// restored Klipper's identify (default: the link's baud=).
    #[arg(long = "klipper-baud", value_name = "BAUD", value_parser = clap::value_parser!(u32).range(1..), help_heading = "Restore")]
    pub klipper_baud: Option<u32>,
    /// Answer the confirmation before the reset (with --port or
    /// --katapult-uuid when the identity is not checked).
    #[arg(long, help_heading = "Restore")]
    pub yes: bool,
}

/// `flash`.
#[derive(clap::Args, Debug)]
pub struct FlashCmd {
    /// What to build, mode and build flags.
    #[command(flatten)]
    pub input: InputArgs,
    /// No positional INPUT.
    #[command(flatten)]
    pub stray: Stray,
    /// The flags `flash` and `debug-run` share.
    #[command(flatten)]
    pub device: DeviceArgs,
    /// How to write the image (default: from the board's bootloader and
    /// link).
    #[arg(long = "flash-method", value_name = "METHOD", value_parser = ["probe-rs", "katapult", "rp2040-rom"], help_heading = "Flash")]
    pub flash_method: Option<String>,
    /// rp2040-rom: an RP2040 already in its ROM bootloader (BOOT held at
    /// plug-in) on this USB port path (1-1.3).
    ///
    /// Written without an identity check, which the come-back check makes
    /// afterwards.
    #[arg(long = "usb-path", value_name = "PATH", value_parser = non_empty(), help_heading = "Flash")]
    pub usb_path: Option<String>,
    /// rp2040-rom fallback: write the UF2 file to the RP2040's boot drive
    /// mounted at DIR (no read-back; the come-back check decides).
    #[arg(long = "uf2-dir", value_name = "DIR", value_parser = non_empty(), help_heading = "Flash")]
    pub uf2_dir: Option<String>,
    /// katapult on CAN: a board already waiting in Katapult (blank or stuck),
    /// named by its CAN UUID (12 hex digits, wire order).
    ///
    /// Written without an identity check, which the come-back check makes
    /// afterwards. Without it the UUID is computed from the chip id the
    /// running image reports. A board running Klipper that answers the
    /// Katapult query is asked to reboot into Katapult first (its state is
    /// unknown: also --accept-unknown-state, or a terminal). Make sure no
    /// Klipper host runs for that board: rebooting it ends what it is doing.
    #[arg(long = "katapult-uuid", value_name = "UUID", value_parser = kiseki_flash::katapult::can::parse_uuid, help_heading = "Flash")]
    pub katapult_uuid: Option<[u8; 6]>,
    /// katapult on CAN: the interface (a board without a printer config; with
    /// one it must be the config's).
    #[arg(long = "can-interface", value_name = "IF", value_parser = non_empty(), help_heading = "Flash")]
    pub can_interface: Option<String>,
    /// katapult: do not back up a board that does not run Kiseki before
    /// writing it.
    ///
    /// By default a board that does not answer as Kiseki (other firmware,
    /// or waiting in Katapult) is read through Katapult into
    /// <device>-<UTC time>.bin and .backup.kdl before the first block is
    /// written, unless its first block is erased; a backup that fails
    /// refuses the flash with nothing written.
    #[arg(
        long = "no-backup",
        conflicts_with = "backup_dir",
        help_heading = "Flash"
    )]
    pub no_backup: bool,
    /// katapult: the directory of that backup (default: <config dir>/<config
    /// name>/backups/ with a printer config, else
    /// $KISEKI_DATA/firmware-backups/).
    #[arg(long = "backup-dir", value_name = "DIR", value_parser = non_empty(), help_heading = "Flash")]
    pub backup_dir: Option<String>,
    /// katapult on a UART: the rate of a board running Klipper there
    /// (default: the link's baud=).
    ///
    /// A board that answers neither Katapult nor Kiseki is asked Klipper's
    /// identify at this rate; one running Klipper for this chip is sent
    /// Klipper's bootloader request after the confirmation.
    #[arg(long = "klipper-baud", value_name = "BAUD", value_parser = clap::value_parser!(u32).range(1..), help_heading = "Flash")]
    pub klipper_baud: Option<u32>,
}

fn non_empty() -> clap::builder::NonEmptyStringValueParser {
    clap::builder::NonEmptyStringValueParser::new()
}

const LONG_ABOUT: &str = "\
Build (and flash) a firmware image. Every firmware image is built with this tool \
(`cargo fw` runs it from the checkout; the binary is `ks-fw`): a bare `cargo build` \
in fw/ fails at once.

Three modes, chosen by which flag names what to build (at most one; no positional argument):

  printer-config mode (the usual way): --config FILE, a printer config (configs/printers/...); \
without it $KISEKI_CONFIG, then $XDG_CONFIG_HOME/kiseki/printer.kdl (~/.config when unset), as \
ks-printer finds it. Its device NAME (--device) is built with the board, link, bootloader, flash \
size, device id (`link id=`), CAN bit rate, eddy probe bus, accelerometer, LED driver and the \
device's `firmware { }` node from the config. Without --device, build, plan and clippy cover \
every device of the config (build: into --out DIR, or a release package's saved images; \
`build --help`), and so does flash (`flash --help`). --config-node is not taken: edit the config.

  board mode: --board FILE|ID, a board file or the id of configs/boards/<id>.board.kdl, built \
with an in-memory config of one device `main` on its first link, changed by --config-node \
(docs/user/04-building-firmware.md).

  test config mode (fw/test-configs/): --test-config FILE, a \
.kdl file whose first node is `test-build board=\"<id or path>\"` (board mode; the rest of the \
file is its config nodes) or `test-build config=\"<printer.kdl>\" device=\"<name>\"`; paths \
are relative to the file. Children: `clippy`, `tick-code` (the checks scripts/check-fw.sh \
runs; `plan` lists them on its `test:` line), `features \"<f>\"..`, \
`set \"<bench-key>\" <value>`. `plan` also shows `same as:`, the equivalent command. \
--device, --config-node, --set, --features, --board-dir and --include-dir are \
refused: the file names them itself.

In a release package every image built is saved under $KISEKI_DATA/firmware-builds/, and `flash` and `debug-run` \
use the saved image of exactly this build when there is one (`flash --help`).";

const AFTER_HELP: &str = "\
Examples:
  cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main
  cargo fw build --config configs/printers/trident-manta-ebb36.kdl --out images
  cargo fw plan --board btt-skr-mini-e3-v3.0
  cargo fw flash --test-config fw/test-configs/skr.kdl
  cargo fw backup --config printer.kdl --device main --out main.bin";

const AFTER_LONG_HELP: &str = "\
Examples:
  cargo fw build --config configs/printers/ender3-skr-mini-eddy.kdl --device main
  cargo fw build --config configs/printers/trident-manta-ebb36.kdl --out images
  cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main
  cargo fw flash --config configs/printers/ender3-skr-mini-eddy.kdl --out images
  cargo fw plan --board btt-skr-mini-e3-v3.0 --config-node 'link \"usb\" id=\"eddy\"'
  cargo fw plan --test-config fw/test-configs/skr.kdl

A printer without Rust (docs/user/05-flashing.md, \"Building on another machine\"):
  ks-fw build-request --config printer.kdl --out req.zip    (on the printer)
  ks-fw build req.zip --out images.zip                       (on a machine with Rust)
  ks-fw import images.zip                                    (on the printer, then ks-fw flash)
or over the LAN, no daemon needed:
  ks-fw build --use-remote-builder --config printer.kdl      (on the printer: waits)
  ks-fw remote-builder --printer printer                     (on a machine with Rust)
or through the printer's daemon, from the machine with Rust:
  KISEKI_TOKEN=PASSWORD ks-fw build --printer http://printer   (then ks-fw flash on the printer)

Exit codes: 0 done; 1 a build error, or a flash that failed after touching the board; \
2 a flash refused before touching the board; 3 the board was left in a bootloader.

Variables named KISEKI_FW_* are the tool's own and may not be set in the environment: the \
options come from the config and the flags. Flashing: \
docs/user/05-flashing.md (probe-rs, katapult over USB and CAN, rp2040-rom).

Developer commands (not listed; `cargo fw help <command>`): plan, clippy, options-file, debug-run.";

const SAVED_HELP: &str = "\
Saved images (release package only): every image ks-fw builds is saved as \
$KISEKI_DATA/firmware-builds/<YYYYMMDD>-<release id>/<board>-<device>-<build hash>.elf \
($KISEKI_DATA: else $XDG_DATA_HOME/kiseki, else ~/.local/share/kiseki), with a \
.key file of everything that went into the build. Without --elf a saved image is used \
when its key is exactly this build's (the firmware source id of `ks-fw source-id`, the \
board files, config, options and features; checked as --elf checks a file; no cargo), \
else the image is built and saved over it; the compiler that built it is recorded, not \
compared. \
--force-rebuild always builds. In a checkout nothing is saved. `build` of a printer \
config without --device saves every device's image the same way, in --out DIR instead \
of $KISEKI_DATA/firmware-builds/ when given (also in a checkout); so does `flash` without --device, which \
then flashes every device from there. Images built on another machine (`ks-fw \
build-request`, then `ks-fw build <request.zip>` there) are stored here by `ks-fw import` \
and used the same way. A package with no Rust toolchain refuses a miss before touching \
anything, saying how to build elsewhere.";

/// The former subcommand names (K-762), refused with the new one.
pub const RENAMED_COMMANDS: [(&str, &str); 2] = [("print", "plan"), ("run", "debug-run")];

/// The flags that do not exist (any more), and the former subcommand
/// names, refused with what to say instead before clap sees them.
fn refuse_former(argv: &[String]) -> Result<(), String> {
    let command = match argv.first().map(String::as_str) {
        Some("help") => argv.get(1),
        _ => argv.first(),
    };
    if let Some(first) = command
        && let Some((old, new)) = RENAMED_COMMANDS.iter().find(|(o, _)| o == first)
    {
        return Err(format!(
            "`{old}` is now `{new}`: `ks-fw {new} ...` (`cargo fw {new}` in a checkout)"
        ));
    }
    // The most common old spelling, `ks-fw plan <board> --board`: `--board`
    // takes the board now, and clap would only say a value is missing.
    if let Some(cmd) = command.filter(|c| !c.starts_with('-'))
        && let Some(i) = argv.iter().position(|a| a == "--board")
        && argv.get(i + 1).is_none_or(|n| n.starts_with('-'))
    {
        let word = argv
            .get(1)
            .filter(|w| !w.starts_with('-') && cmd != "options-file" && argv[0] != "help");
        return Err(match word {
            Some(w) => format!(
                "`--board` takes the board file or id now, after the flag: `ks-fw {cmd} --board {w}` \
                 (no positional INPUT any more)"
            ),
            None => format!(
                "`--board` needs a board file or id: `ks-fw {cmd} --board ID` \
                 (no positional INPUT any more)"
            ),
        });
    }
    for arg in argv {
        let Some(flag) = arg.strip_prefix("--") else {
            continue;
        };
        let name = flag.split_once('=').map_or(flag, |(n, _)| n);
        if let Some((_, node)) = REMOVED_FLAGS.iter().find(|(n, _)| *n == name) {
            return Err(format!(
                "--{name} is gone: say it in the config: {node} \
                 (with a printer config: edit the config)"
            ));
        }
    }
    Ok(())
}

/// Clap's parse of the arguments after the program name (help and version
/// come back as errors of their kinds).
pub fn cli(argv: &[String]) -> Result<Cli, clap::Error> {
    use clap::Parser as _;
    Cli::try_parse_from(std::iter::once("cargo fw".to_string()).chain(argv.iter().cloned()))
}

/// A clap error as one message without its `error: ` prefix (the caller
/// adds its own).
fn clap_msg(e: &clap::Error) -> String {
    let t = e.render().to_string();
    t.trim_end()
        .strip_prefix("error: ")
        .unwrap_or(t.trim_end())
        .to_string()
}

fn flash_args(d: DeviceArgs, run: bool) -> FlashArgs {
    FlashArgs {
        port: d.port,
        probe: d.probe,
        force_release: d.force_release,
        allow_link_change: d.allow_link_change,
        force_firmware_change: d.force_firmware_change,
        yes: d.yes,
        dead_board: d.dead_board,
        accept_unknown_state: d.accept_unknown_state,
        run,
        ..FlashArgs::default()
    }
}

/// Parse the arguments after the program name (the subcommand first).
pub fn parse(argv: &[String]) -> Result<Args, String> {
    refuse_former(argv)?;
    let c = cli(argv).map_err(|e| clap_msg(&e))?;
    let mut a = Args::default();
    let mut stray: Vec<String> = Vec::new();
    let command;
    let input = match c.command {
        Command::Build(b) => {
            command = "build";
            stray = b.stray.stray;
            a.out = b.out;
            if let Some(url) = b.printer {
                return printer_build(url, b.token, a.out, &b.input, &stray);
            }
            if b.use_remote_builder {
                if a.out.is_some() {
                    return Err(
                        "`build --use-remote-builder` writes no file: --out is not taken \
                                (the images are stored as `ks-fw import` stores them)"
                            .into(),
                    );
                }
                if b.input.board.is_some() || b.input.test_config.is_some() {
                    return Err(
                        "`build --use-remote-builder` takes a printer config (--config \
                                FILE, or the default one), not --board or --test-config"
                            .into(),
                    );
                }
                if let Some(x) = stray.first() {
                    return Err(format!(
                        "`build --use-remote-builder` takes no positional argument (`{x}` \
                         given): name the printer config with --config FILE"
                    ));
                }
                a.remote = Some(Remote::Listen {
                    port: b.listen_port.unwrap_or(crate::listen::DEFAULT_PORT),
                });
                b.input
            } else {
                // `build <request zip>`: one positional that is a zip file.
                if let [zip] = stray.as_slice()
                    && crate::bundle::looks_like_zip(std::path::Path::new(zip))
                {
                    return request_build(zip, a.out, &b.input);
                }
                b.input
            }
        }
        Command::BuildRequest(r) => {
            command = "build-request";
            stray = r.stray.stray;
            a.out = r.out;
            a.remote = Some(Remote::Request);
            if r.input.board.is_some() || r.input.test_config.is_some() {
                return Err(
                    "build-request takes a printer config (--config FILE, or the default one), \
                     not --board or --test-config"
                        .into(),
                );
            }
            r.input
        }
        Command::RemoteBuilder(r) => {
            crate::daemon::Printer::parse_listener(&r.printer, crate::listen::DEFAULT_PORT)?;
            return Ok(Args {
                remote: Some(Remote::Builder {
                    printer: r.printer,
                    poll_ms: r.poll_interval_ms,
                }),
                ..Args::default()
            });
        }
        Command::Import(i) => {
            return Ok(Args {
                remote: Some(Remote::Import {
                    file: i.file,
                    origin: i.origin,
                }),
                ..Args::default()
            });
        }
        Command::Plan(p) => {
            command = "plan";
            stray = p.stray.stray;
            a.print = true;
            p.input
        }
        Command::Clippy(p) => {
            command = "clippy";
            stray = p.stray.stray;
            a.clippy = true;
            p.input
        }
        Command::OptionsFile(o) => {
            command = "options-file";
            // The former INPUT came first: `options-file INPUT PATH`.
            if let Some(path) = o.stray.first() {
                return Err(format!(
                    "options-file takes PATH only (`{}` and `{path}` given): what to build is \
                     named by --config FILE, --board FILE|ID or --test-config FILE",
                    o.path
                ));
            }
            a.options_file = Some(o.path);
            o.input
        }
        Command::Flash(f) => {
            command = "flash";
            stray = f.stray.stray;
            a.print = f.device.dry_run;
            a.elf = f.device.elf.clone();
            a.force_rebuild = f.device.force_rebuild;
            a.out = f.device.out.clone();
            a.flash = Some(FlashArgs {
                method: f.flash_method,
                usb_path: f.usb_path,
                uf2_dir: f.uf2_dir,
                katapult_uuid: f.katapult_uuid,
                can_interface: f.can_interface,
                no_backup: f.no_backup,
                backup_dir: f.backup_dir,
                klipper_baud: f.klipper_baud,
                ..flash_args(f.device, false)
            });
            f.input
        }
        Command::Backup(b) => {
            command = "backup";
            stray = b.stray.stray;
            a.print = b.dry_run;
            let dir = b.out.ends_with('/');
            if !dir && (!b.out.ends_with(".bin") || b.out.ends_with("/.bin") || b.out == ".bin") {
                return Err(format!(
                    "--out {}: the backup's raw file must be named NAME.bin (it is written as NAME.bin and \
                     NAME.backup.kdl), or a directory end in / (DIR/: each device into DIR/<device>.bin)",
                    b.out
                ));
            }
            a.backup = Some(b.out);
            a.flash = Some(FlashArgs {
                port: b.port,
                katapult_uuid: b.katapult_uuid,
                can_interface: b.can_interface,
                force_release: b.force_release,
                accept_unknown_state: b.accept_unknown_state,
                klipper_baud: b.klipper_baud,
                yes: b.yes,
                ..FlashArgs::default()
            });
            b.input
        }
        Command::Restore(b) => {
            command = "restore";
            a.print = b.dry_run;
            a.restore = Some(b.file.unwrap_or_default());
            a.flash = Some(FlashArgs {
                backup_dir: b.backup_dir,
                port: b.port,
                katapult_uuid: b.katapult_uuid,
                can_interface: b.can_interface,
                force_release: b.force_release,
                accept_unknown_state: b.accept_unknown_state,
                klipper_baud: b.klipper_baud,
                yes: b.yes,
                ..FlashArgs::default()
            });
            b.input
        }
        Command::SourceId(_) => {
            return Err(
                "`source-id` builds nothing: it is run by itself (`ks-fw source-id`)".into(),
            );
        }
        Command::DebugRun(r) => {
            command = "debug-run";
            stray = r.stray.stray;
            a.print = r.device.dry_run;
            a.elf = r.device.elf.clone();
            a.force_rebuild = r.device.force_rebuild;
            a.out = r.device.out.clone();
            a.flash = Some(flash_args(r.device, true));
            r.input
        }
    };
    if let Some(x) = stray.first() {
        let named = input.board.is_some() || input.test_config.is_some() || input.config.is_some();
        return Err(stray_message(command, x, named));
    }
    if let Some(b) = input.board {
        a.input = b;
        a.board_mode = true;
    } else if let Some(t) = input.test_config {
        a.input = t;
        a.test_mode = true;
    } else if let Some(c) = input.config {
        a.input = c;
    }
    a.device = input.device;
    a.config_nodes = input.config_nodes;
    a.board_dirs = input.board_dirs;
    a.include_dirs = input.include_dirs;
    for f in &input.features {
        if f.is_empty() {
            return Err(
                "--features: the value (or an item of it) is empty; leave the flag out".into(),
            );
        }
        check_feature(f, "--features")?;
        a.features.push(f.clone());
    }
    for v in &input.set {
        let Some((k, val)) = v.split_once('=') else {
            return Err(format!("--set {v}: expected KEY=VALUE"));
        };
        let key = bench_key(k, val, "--set", "with --board: --config-node, see --help")?;
        a.add(key, val.to_string(), &format!("--set {k}"))?;
    }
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
    if a.test_mode && !a.input.ends_with(".kdl") {
        return Err(format!(
            "--test-config {}: expected a `.kdl` test config (fw/test-configs/<x>.kdl)",
            a.input
        ));
    }
    if !a.board_mode && !a.test_mode && !a.input.is_empty() {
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
                "--config {}: not a printer config (expected a `.kdl` file: `cargo fw build --config configs/printers/<x>.kdl --device <name>`)",
                a.input
            ));
        }
        if is_board_file || !a.input.ends_with(".kdl") {
            return Err(format!(
                "--config {0}: a board, not a printer config: use `--board {0}` to build the board \
                 itself, or give a printer config (`--config <printer>.kdl --device <name>`)",
                a.input
            ));
        }
    }
    Ok(a)
}

/// `build <request zip> --out FILE`: nothing else names what to build
/// (the request does).
fn request_build(zip: &str, out: Option<String>, input: &InputArgs) -> Result<Args, String> {
    let given = input_flags(input);
    if !given.is_empty() {
        return Err(format!(
            "`build {zip}`: a build request names everything it builds; {} cannot be given with it",
            given.join(", ")
        ));
    }
    if out.is_none() {
        return Err(format!(
            "`build {zip}` writes one images zip: give --out FILE (`ks-fw build {zip} --out images.zip`)"
        ));
    }
    Ok(Args {
        out,
        remote: Some(Remote::Build(zip.to_string())),
        ..Args::default()
    })
}

/// `build --printer URL [--token T] [--out FILE]`: the daemon's
/// request names what to build.
fn printer_build(
    url: String,
    token: Option<String>,
    out: Option<String>,
    input: &InputArgs,
    stray: &[String],
) -> Result<Args, String> {
    if let Some(x) = stray.first() {
        return Err(format!(
            "`build --printer {url}` takes no positional argument (`{x}` given): the daemon's \
             request names what to build"
        ));
    }
    let given = input_flags(input);
    if !given.is_empty() {
        return Err(format!(
            "`build --printer {url}`: the daemon's build request names everything it builds; {} \
             cannot be given with it",
            given.join(", ")
        ));
    }
    crate::daemon::Printer::parse(&url)?;
    Ok(Args {
        out,
        remote: Some(Remote::Printer { url, token }),
        ..Args::default()
    })
}

/// The input flags given (what a request names instead).
fn input_flags(input: &InputArgs) -> Vec<&'static str> {
    [
        ("--config", input.config.is_some()),
        ("--board", input.board.is_some()),
        ("--test-config", input.test_config.is_some()),
        ("--device", input.device.is_some()),
        ("--board-dir", !input.board_dirs.is_empty()),
        ("--include-dir", !input.include_dirs.is_empty()),
        ("--config-node", !input.config_nodes.is_empty()),
        ("--features", !input.features.is_empty()),
        ("--set", !input.set.is_empty()),
    ]
    .iter()
    .filter(|(_, on)| *on)
    .map(|(n, _)| *n)
    .collect()
}

/// The refusal of a leftover positional argument: the input is named by a
/// flag now. `named`: a flag already names the input, so the word is just
/// unexpected. Otherwise the flag that fits the word: a board file or id
/// (anything not ending `.kdl`, or ending `.board.kdl`) `--board`, a file
/// that is a test config `--test-config`, else `--config`.
fn stray_message(command: &str, x: &str, named: bool) -> String {
    if named {
        return format!(
            "unexpected argument `{x}`: `ks-fw {command}` takes no positional argument, \
             and a flag already names what to build"
        );
    }
    let flag = if x.ends_with(kiseki_board::FILE_SUFFIX) || !x.ends_with(".kdl") {
        "--board"
    } else if std::fs::read_to_string(x).is_ok_and(|s| s.contains(crate::testcfg::HEADER)) {
        "--test-config"
    } else {
        "--config"
    };
    format!(
        "`{x}`: no positional INPUT any more; name what to build with a flag: \
         `ks-fw {command} --config {x}` (printer config), `--board {x}` (board file or id) or \
         `--test-config {x}` (test config); `ks-fw {command} {flag} {x}` is the likely one"
    )
}

impl Args {
    /// Fill in the printer config of printer-config mode when `--config`
    /// was not given: `$KISEKI_CONFIG`, then the XDG file
    /// (`kiseki_config::lookup`). Returns the line saying which file was
    /// used when it came from the environment. A board or test config
    /// takes no default.
    pub fn resolve_config(
        &mut self,
        env: &dyn Fn(&str) -> Option<String>,
        exists: &dyn Fn(&std::path::Path) -> bool,
    ) -> Result<Option<String>, String> {
        let names_no_config = matches!(
            self.remote,
            Some(
                Remote::Build(_)
                    | Remote::Import { .. }
                    | Remote::Printer { .. }
                    | Remote::Builder { .. }
            )
        );
        if self.board_mode || self.test_mode || names_no_config || !self.input.is_empty() {
            return Ok(None);
        }
        let c = kiseki_config::lookup::find_config(None, env, exists)?;
        self.input = c.path.display().to_string();
        Ok(c.note())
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
        if let Some((_, why)) = kiseki_board::build_options::REMOVED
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

#[cfg(test)]
mod tests {
    /// An empty `--features` value or item is refused, as before clap.
    #[test]
    fn an_empty_feature_is_refused() {
        let a = |s: &str| {
            let v: Vec<String> = ["build", "--board", "x"]
                .into_iter()
                .chain(s.split_whitespace())
                .map(String::from)
                .collect();
            super::parse(&v)
        };
        for bad in ["--features=", "--features a,,b", "--features ,"] {
            let e = a(bad).err().unwrap_or_default();
            assert!(e.contains("is empty"), "{bad}: {e}");
        }
        let e = a("--features bench-stream").err().unwrap_or_default();
        assert!(!e.contains("is empty"), "{e}");
    }

    /// `flash --no-backup` and `--backup-dir` reach the flash flags, and do
    /// not go together; the automatic backup is on by default, off with
    /// `--no-backup` and for `debug-run`.
    #[test]
    fn flash_backup_flags() {
        let a = |s: &str| {
            let v: Vec<String> = s.split_whitespace().map(String::from).collect();
            super::parse(&v)
        };
        let cwd = std::path::Path::new("/w");
        let data = std::path::Path::new("/d");
        let ok = a("flash --config p.kdl --device main").unwrap_or_default();
        let auto = crate::flash::auto_backup(&ok, cwd, data, "2026-12-19T10:22:31Z".into());
        assert_eq!(
            auto.as_ref().map(|b| b.dir.clone()),
            Some(std::path::PathBuf::from("/w/p/backups"))
        );
        assert_eq!(auto.and_then(|b| b.config).as_deref(), Some("p.kdl"));
        let ok = a("flash --config p.kdl --device main --backup-dir bk").unwrap_or_default();
        assert_eq!(
            ok.flash.as_ref().and_then(|f| f.backup_dir.as_deref()),
            Some("bk")
        );
        let ok = a("flash --config p.kdl --device main --no-backup").unwrap_or_default();
        assert!(ok.flash.as_ref().is_some_and(|f| f.no_backup));
        assert_eq!(
            crate::flash::auto_backup(&ok, cwd, data, String::new()),
            None
        );
        let e = a("flash --config p.kdl --no-backup --backup-dir bk")
            .err()
            .unwrap_or_default();
        assert!(
            e.contains("--no-backup") || e.contains("--backup-dir"),
            "{e}"
        );
        let ok = a("flash --config p.kdl --device main --klipper-baud 115200").unwrap_or_default();
        assert_eq!(ok.flash.and_then(|f| f.klipper_baud), Some(115_200));
        let ok = a("backup --config p.kdl --out m.bin --klipper-baud 250000").unwrap_or_default();
        assert_eq!(ok.flash.and_then(|f| f.klipper_baud), Some(250_000));
        assert!(a("flash --config p.kdl --klipper-baud 0").is_err());
        let ok = a("debug-run --config p.kdl --device main").unwrap_or_default();
        assert_eq!(
            crate::flash::auto_backup(&ok, cwd, data, String::new()),
            None
        );
    }

    /// `backup`: `--out NAME.bin` is required and must end in `.bin`; the
    /// board selection goes to the flash flags.
    #[test]
    fn backup_needs_out_named_bin() {
        let a = |s: &str| {
            let v: Vec<String> = s.split_whitespace().map(String::from).collect();
            super::parse(&v)
        };
        let ok =
            a("backup --config p.kdl --device main --out x/main.bin --port /dev/ttyACM0 --yes")
                .unwrap_or_default();
        assert_eq!(ok.backup.as_deref(), Some("x/main.bin"));
        let f = ok.flash.unwrap_or_default();
        assert_eq!(f.port.as_deref(), Some("/dev/ttyACM0"));
        assert!(f.yes && !f.run);
        for bad in ["main.img", "main", ".bin", "dir/.bin"] {
            let e = a(&format!("backup --config p.kdl --out {bad}"))
                .err()
                .unwrap_or_default();
            assert!(e.contains("NAME.bin"), "{bad}: {e}");
        }
        let e = a("backup --config p.kdl --device main")
            .err()
            .unwrap_or_default();
        assert!(e.contains("--out"), "{e}");
    }

    /// `restore FILE`: the file goes to `restore`, the board selection to
    /// the flash flags; no automatic backup.
    #[test]
    fn restore_takes_the_file_and_the_board_selection() {
        let a = |s: &str| {
            let v: Vec<String> = s.split_whitespace().map(String::from).collect();
            super::parse(&v)
        };
        let ok = a("restore x/main.backup.kdl --config p.kdl --device main --katapult-uuid 0a1b2c3d4e5f --yes")
            .unwrap_or_default();
        assert_eq!(ok.restore.as_deref(), Some("x/main.backup.kdl"));
        assert!(!ok.print);
        let f = ok.flash.clone().unwrap_or_default();
        assert_eq!(f.katapult_uuid, Some([0x0a, 0x1b, 0x2c, 0x3d, 0x4e, 0x5f]));
        assert!(f.yes && !f.run);
        let cwd = std::path::Path::new("/w");
        let data = std::path::Path::new("/d");
        assert_eq!(
            crate::flash::auto_backup(&ok, cwd, data, String::new()),
            None
        );
        let ok = a("restore m.bin --config p.kdl --dry-run").unwrap_or_default();
        assert!(ok.print);
        // every device: a directory, or no file (the automatic backups)
        let ok = a("restore --config p.kdl --backup-dir bk").unwrap_or_default();
        assert_eq!(ok.restore.as_deref(), Some(""));
        assert_eq!(ok.flash.and_then(|f| f.backup_dir).as_deref(), Some("bk"));
        let ok = a("backup --config p.kdl --out all/").unwrap_or_default();
        assert_eq!(ok.backup.as_deref(), Some("all/"));
    }

    #[test]
    fn the_command_line_definition_is_consistent() {
        use clap::CommandFactory as _;
        super::Cli::command().debug_assert();
    }
}
