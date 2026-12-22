// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Resolving a command line to what the tool does: a pure function of the
//! arguments, the board file and the chip table (no cargo is run here).

use crate::args::Args;
use kiseki_board::build_options::{BUILD_OPTIONS_VAR, BuildOptions, OptionKey, defmt_log};
use kiseki_board::build_target::{BuildTarget, build_target};
use kiseki_board::{Board, FILE_SUFFIX};
use std::path::{Path, PathBuf};

/// Everything one build needs.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Board id (file stem).
    pub board_id: String,
    /// The board file the firmware build script reads: the one the tool
    /// found, or the merged copy of it when its `based-on` chain is not
    /// the one a load with no search path finds ([`BuildBoard`]).
    pub board_file: PathBuf,
    /// The merged board file's text when `board_file` is that copy (a
    /// build writes it, `plan` does not), else `None`.
    pub board_text: Option<String>,
    /// The board file the tool found, when `board_file` is its merged copy.
    pub board_source: Option<PathBuf>,
    /// Why `board_file` is a merged copy ([`BuildBoard::reason`]).
    pub board_merge_reason: &'static str,
    /// The link the image is built for (the board's own spelling).
    pub link: String,
    /// The chip table row.
    pub target: BuildTarget,
    /// Cargo profile.
    pub profile: &'static str,
    /// The resolved options (what the options file holds).
    pub options: BuildOptions,
    /// The options file's text (canonical).
    pub options_text: String,
    /// Where the options file is written.
    pub options_path: PathBuf,
    /// Arguments to `cargo`, run with `fw/` as the working directory.
    pub cargo_args: Vec<String>,
    /// Variables set for cargo.
    pub env_set: Vec<(String, String)>,
    /// The cargo target directory.
    pub target_dir: PathBuf,
    /// The ELF cargo writes.
    pub elf: PathBuf,
    /// The UF2 file written next to the ELF (RP2040).
    pub uf2: Option<PathBuf>,
    /// Name of a copy made by `--out`, without extension.
    pub copy_name: String,
    /// Printer-config mode: where each derived option came from (`plan`).
    pub sources: Vec<String>,
    /// The build hash the image will report (`BOARD_HASH`): the board, the
    /// link, the options and the cargo features beyond the chip's; what the
    /// host expects of a config's image.
    pub build_hash: u64,
    /// The flash step's view of the image (`flash`, `debug-run`).
    pub flash: FlashFacts,
    /// Board mode: the config made in memory, as `plan` shows it.
    pub config: Option<String>,
    /// `--elf`: `elf` is a prebuilt image given by the caller; nothing is
    /// built and its build identity is checked before the flash.
    pub prebuilt: bool,
    /// The image has no status LED: the board has no `led` and the config
    /// sets no `status-pin` (`plan` says so).
    pub no_status_led: bool,
    /// A test config: its checks and the equivalent command (`plan`).
    pub test: Option<TestInfo>,
    /// The image has its stack below the statics (K-618, the STM32F103:
    /// `kiseki_fw_support::chip::stack_below_statics`): after the link the
    /// build runs `fw/check-stack-frames.sh` on it and fails when a frame
    /// could jump the reserved range below the SRAM (`run.rs`).
    pub frame_check: bool,
}

/// What `plan` says of a test config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestInfo {
    /// The header's `clippy`.
    pub clippy: bool,
    /// The header's `tick-code`.
    pub tick_code: bool,
    /// The equivalent command line (board or printer-config mode).
    pub same_as: String,
}

impl TestInfo {
    /// The `test:` line's value: the checks in a fixed order, or `none`.
    pub fn checks(&self) -> String {
        let v: Vec<&str> = [(self.clippy, "clippy"), (self.tick_code, "tick-code")]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| *n)
            .collect();
        if v.is_empty() {
            "none".into()
        } else {
            v.join(" ")
        }
    }
}

/// What the flash step needs from the build: the chip, the resolved
/// bootloader and link, and in printer-config mode the device's ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlashFacts {
    /// The board file's `mcu` (the probe-rs chip name).
    pub chip: String,
    /// The chip is an RP2040.
    pub rp2040: bool,
    /// The resolved bootloader kind (`none`, `katapult`, `sd-card`, ...).
    pub bootloader: String,
    /// The link's physical kind: `usb`, `can` or `uart`.
    pub link_kind: &'static str,
    /// Printer-config mode: the device name.
    pub device: Option<String>,
    /// The config's `link id=`.
    pub id: Option<String>,
    /// The config's `link previous-id=`.
    pub previous_id: Option<String>,
    /// The config's `link id-suffix="chip"`: `id` is `<prefix>-xxxx`, from
    /// the board's chip.
    pub chip_suffix: bool,
    /// A serial path the config names for the device.
    pub config_path: Option<String>,
    /// The config's CAN interface (`link "can" interface=`).
    pub can_interface: Option<String>,
    /// The config's CAN bit rate (`link "can" bitrate=`).
    pub can_bitrate: Option<u32>,
    /// The UART link.s baud rate (the `uart-baud` option, else its
    /// default), for a UART link.
    pub uart_baud: Option<u32>,
    /// The rate Katapult runs its UART at when it is not the link's (the
    /// board file's `bootloader "katapult" baud=`), for a UART link.
    pub katapult_baud: Option<u32>,
    /// Absolute address the image starts at (flash start + bootloader
    /// offset, the `bootloader` option's `@offset` when given).
    pub app_start: u32,
    /// End of the writable flash window (absolute, exclusive):
    /// `Mcu::window_end_kib`.
    pub flash_end: u32,
    /// The CAN interface the device's image provides to the host
    /// (`bridge ... interface=`), in printer-config mode.
    pub bridge: Option<String>,
}

/// Where the tool runs: the repository, the caller's directory, and the
/// cargo target directory as cargo reports it (`None`: `fw/target`).
#[derive(Clone, Debug)]
pub struct Where {
    /// Repository root (holds `fw/` and `configs/`).
    pub repo: PathBuf,
    /// The caller's working directory (relative paths start here).
    pub cwd: PathBuf,
    /// `target_directory` of `cargo metadata` in `fw/` (honours
    /// `CARGO_TARGET_DIR`, `build.target-dir`); `None`: `fw/target`.
    pub target_dir: Option<PathBuf>,
}

/// The prefix of the variables between the tool and the firmware build
/// (`KISEKI_FW_BUILD_OPTIONS`): the tool's own, never the caller's.
pub const FW_VAR_PREFIX: &str = "KISEKI_FW_";

/// Whether a variable is the tool's own: any `KISEKI_FW_*`. Other
/// `KISEKI_*` variables (`KISEKI_CONFIG`, `KISEKI_VCAN`) are not.
pub fn is_build_var(k: &str) -> bool {
    k.starts_with(FW_VAR_PREFIX)
}

/// A tool variable ([`is_build_var`]) set in the caller's environment is an
/// error: the options of a tool build come from its config and flags only
/// (one source), and `ks-fw` sets `KISEKI_FW_BUILD_OPTIONS` itself. Empty
/// values count as unset.
pub fn check_env(vars: impl IntoIterator<Item = (String, String)>) -> Result<(), String> {
    let mut set: Vec<String> = vars
        .into_iter()
        .filter(|(k, v)| is_build_var(k) && !v.is_empty())
        .map(|(k, _)| k)
        .collect();
    if set.is_empty() {
        return Ok(());
    }
    set.sort();
    Err(format!(
        "{} {} set in the environment; `ks-fw` takes its options from the config and \
         its flags only (and sets {BUILD_OPTIONS_VAR} itself). Unset {}",
        set.join(", "),
        if set.len() == 1 { "is" } else { "are" },
        if set.len() == 1 { "it" } else { "them" },
    ))
}

/// Whether a variable shapes the build (flags, wrapper, profile, target,
/// runner, linker) and so would make the image depend on the caller's
/// environment. `fw/.cargo/config.toml` is the one source for these.
/// `CARGO_TARGET_DIR` and `CARGO_BUILD_TARGET_DIR` are kept: the tool asks
/// cargo where the target directory is (`Where::target_dir`).
pub fn shapes_build(k: &str) -> bool {
    if matches!(k, "CARGO_TARGET_DIR" | "CARGO_BUILD_TARGET_DIR") {
        return false;
    }
    matches!(
        k,
        "RUSTFLAGS"
            | "RUSTDOCFLAGS"
            | "RUSTC"
            | "RUSTDOC"
            | "RUSTC_WRAPPER"
            | "RUSTC_WORKSPACE_WRAPPER"
            | "CARGO_INCREMENTAL"
    ) || k.starts_with("CARGO_ENCODED_")
        || k.starts_with("CARGO_BUILD_")
        || k.starts_with("CARGO_TARGET_")
        || k.starts_with("CARGO_PROFILE_")
        || k.starts_with("CARGO_UNSTABLE_")
        || k.starts_with("CARGO_PATCH_")
        || k.starts_with("CARGO_HOST_")
}

/// The environment variables to remove from cargo's: the build variables
/// ([`is_build_var`]), the build-shaping ones (`shapes_build`) and the ones the outer `cargo run`
/// sets for this tool, which would otherwise leak into the build scripts of
/// the inner cargo.
pub fn env_to_remove(vars: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = vars
        .into_iter()
        .filter(|k| {
            is_build_var(k)
                || shapes_build(k)
                || k.starts_with("CARGO_PKG_")
                || k.starts_with("CARGO_BIN_EXE_")
                || matches!(
                    k.as_str(),
                    "CARGO_MANIFEST_DIR"
                        | "CARGO_MANIFEST_PATH"
                        | "CARGO_PRIMARY_PACKAGE"
                        | "CARGO_BIN_NAME"
                        | "CARGO_CRATE_NAME"
                )
        })
        .collect();
    v.sort();
    v
}

/// The build-shaping variables among those set (for the note the tool prints).
pub fn shaping_removed(vars: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
    let mut v: Vec<String> = vars
        .into_iter()
        .filter(|(k, _)| shapes_build(k))
        .map(|(k, _)| k)
        .collect();
    v.sort();
    v
}

/// `target_directory` out of the text of `cargo metadata --format-version 1`.
pub fn target_directory(metadata: &str) -> Option<String> {
    let rest = metadata.split("\"target_directory\":\"").nth(1)?;
    let mut out = String::new();
    let mut chars = rest.chars();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
}

/// The root a flash-only run (`--elf`) uses in place of the checkout: the
/// nearest directory, among the ancestors of each start in turn (the input
/// file's directory, then the caller's), that holds a `configs/boards`
/// directory. It matters for board mode (a board given by id is looked up in
/// its `configs/boards`) and for the `board` option's text; a printer
/// config's boards are found as for a build (beside the config, `boards/`,
/// `../boards`, `--board-dir`, the release package or deploy tree). The build hash holds the board's content and
/// link, never its name or path, so where the board file was found does not
/// change it.
pub fn find_root(starts: &[&Path]) -> Option<PathBuf> {
    starts
        .iter()
        .flat_map(|s| s.ancestors())
        .find(|d| d.join("configs/boards").is_dir())
        .map(Path::to_path_buf)
}

/// The tree a build uses (`fw/` and `configs/`): the directory above the
/// tool's own binary when that holds `fw/Cargo.toml` and `configs/` (a
/// release package, `scripts/build-release-package.sh`: `kiseki/bin/ks-fw`
/// beside `kiseki/fw` and `kiseki/configs`), else `built_from`, the
/// checkout the tool was compiled in. A checkout's `target/<profile>/` has
/// no `fw/` beside it, so a tool there keeps using its checkout. A tool in a
/// deploy tree, whose `fw/` holds images, builds nothing and does not ask.
pub fn tree_root(exe: Option<&Path>, built_from: &Path) -> PathBuf {
    package_root(exe).unwrap_or_else(|| built_from.to_path_buf())
}

/// The release package the tool runs from: the directory above its binary
/// when that holds `fw/Cargo.toml` and `configs/` (see [`tree_root`]);
/// `None` in a checkout. A package saves the images it builds
/// ([`crate::saved`]). The one rule every program uses
/// ([`kiseki_config::search::package_root`]).
pub fn package_root(exe: Option<&Path>) -> Option<PathBuf> {
    kiseki_config::search::package_root(exe)
}

/// Make `p` a plan of the prebuilt image `elf` (`--elf`, or a saved image):
/// no build, no UF2.
pub fn into_prebuilt(mut p: Plan, elf: PathBuf) -> Plan {
    p.elf = elf;
    p.uf2 = None;
    p.prebuilt = true;
    // Nothing is built, so nothing runs the frame check: an image of that
    // layout is checked when `ks-fw` builds it.
    p.frame_check = false;
    p
}

/// The ids of the board files in `configs/boards`.
pub fn board_ids(repo: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(repo.join("configs/boards"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_suffix(FILE_SUFFIX).map(str::to_string)
        })
        .collect();
    ids.sort();
    ids
}

/// 64-bit FNV-1a, for the options file name (not a security hash).
fn fnv64(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Resolve the arguments.
pub fn plan(args: &Args, at: &Where) -> Result<Plan, String> {
    if let Some(h) = crate::testcfg::detect(args, at)? {
        return crate::testcfg::plan(args, at, &h);
    }
    if args.board_mode {
        plan_board(args, at)
    } else {
        crate::printer::plan_printer(args, at)
    }
}

/// Whether the command covers every device of a printer config (K-761):
/// `build`, `plan` or `clippy` of a printer config (not a board, not a
/// test config) without `--device`.
pub fn is_every_device(args: &Args, at: &Where) -> Result<bool, String> {
    Ok(args.flash.is_none()
        && args.elf.is_none()
        && args.options_file.is_none()
        && !args.board_mode
        && args.device.is_none()
        && crate::testcfg::detect(args, at)?.is_none())
}

/// Whether the command is `flash` of a printer config (not a board, not a
/// test config) without `--device` (K-735): every device of the config.
/// `debug-run` stays one device.
pub fn is_flash_every(args: &Args, at: &Where) -> Result<bool, String> {
    Ok(args.flash.as_ref().is_some_and(|f| !f.run)
        && args.options_file.is_none()
        && !args.board_mode
        && args.device.is_none()
        && crate::testcfg::detect(args, at)?.is_none())
}

/// The flags of `flash` that name or describe one board, given in `f`:
/// refused by `flash` without `--device` of a config with more than one
/// device (the user's decision on K-735, 2026-12-14). `--dead-board`,
/// `--force-firmware-change`, `--allow-link-change` and `--flash-method`
/// say something about one board that would be wrong, or would lift a
/// refusal, for the others. `--yes`, `--force-release`,
/// `--accept-unknown-state` and `--can-interface` apply to every device.
pub fn one_board_flags(f: &crate::args::FlashArgs) -> Vec<&'static str> {
    [
        ("--port", f.port.is_some()),
        ("--probe", f.probe.is_some()),
        ("--usb-path", f.usb_path.is_some()),
        ("--uf2-dir", f.uf2_dir.is_some()),
        ("--katapult-uuid", f.katapult_uuid.is_some()),
        ("--dead-board", f.dead_board),
        ("--force-firmware-change", f.force_firmware_change),
        ("--allow-link-change", f.allow_link_change),
        ("--flash-method", f.method.is_some()),
    ]
    .into_iter()
    .filter_map(|(n, on)| on.then_some(n))
    .collect()
}

/// cargo's target directory of a build at `at` (`fw/target` unless
/// `cargo metadata` says otherwise).
pub fn target_dir(at: &Where) -> PathBuf {
    at.target_dir
        .clone()
        .unwrap_or_else(|| at.repo.join("fw/target"))
}

/// The board file a build hands the firmware build script, which loads it
/// with no search path (`Board::load`: each base beside the file naming
/// it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildBoard {
    /// The file the `board` option names.
    pub file: PathBuf,
    /// `Some`: `file` is the merged copy of `source`, with this text.
    pub text: Option<String>,
    /// The board file the tool found, when `file` is its merged copy.
    pub source: Option<PathBuf>,
    /// Why `file` is a merged copy (empty when it is not): what the tool
    /// resolved that a load beside the file does not.
    pub reason: &'static str,
}

impl BuildBoard {
    /// A board file the build script reads as it is.
    pub fn as_is(file: PathBuf) -> BuildBoard {
        BuildBoard {
            file,
            text: None,
            source: None,
            reason: "",
        }
    }
}

/// The board file the build script is to read for the board file `file`,
/// whose bases the tool looked up in `search` first (as every host loader
/// does). When a load with no search path reads the same files, the file
/// itself: the same files merged the same way are the same board, so the
/// same hash. Otherwise (a base found through the search path, or one
/// beside the file overridden by another earlier in it) the merged board
/// (`Board::effective_with_search_path`), which has no `based-on` and
/// loads to the same board, as `<target>/kiseki-build/boards/<digest of
/// its text>/<id>.board.kdl`: written by a build, named by its content so
/// an unchanged board keeps its path and a changed one never takes an old
/// one's.
pub fn build_board(file: &Path, search: &[PathBuf], at: &Where) -> Result<BuildBoard, String> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let chain = |files: Vec<PathBuf>| files.iter().map(|f| canon(f)).collect::<Vec<_>>();
    let searched = Board::files_with_search_path(file, search)
        .map_err(|e| format!("board file {} does not load:\n{e}", file.display()))?;
    let id = kiseki_board::board_id(file).map_err(|d| d.to_string())?;
    let reason = match Board::files(file) {
        Ok(beside) if chain(beside.clone()) == chain(searched.clone()) => {
            return Ok(BuildBoard::as_is(file.to_path_buf()));
        }
        Ok(_) => {
            "a base beside the file is replaced by a file of its id earlier in the board search"
        }
        Err(_) => {
            let stem = |f: &PathBuf| {
                f.file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_suffix(FILE_SUFFIX))
                    .map(str::to_string)
            };
            if searched
                .iter()
                .filter(|f| stem(f).as_deref() == Some(&id))
                .count()
                > 1
            {
                "the board is based on its own id (an override), which a load beside the file takes for a cycle"
            } else {
                "a base is found only through the board search, not beside the file that names it"
            }
        }
    };
    let text = Board::effective_with_search_path(file, search)
        .map_err(|e| format!("board file {} does not load:\n{e}", file.display()))?;
    let path = target_dir(at)
        .join("kiseki-build")
        .join("boards")
        .join(format!("{:016x}", fnv64(&text)))
        .join(format!("{id}{FILE_SUFFIX}"));
    Ok(BuildBoard {
        file: path,
        text: Some(text),
        source: Some(file.to_path_buf()),
        reason,
    })
}

/// The search path of a board file given to the tool by itself (board
/// mode): its own directory, then the shipped boards (`configs/boards` of
/// the tree the tool builds from). The file's directory stands where a
/// printer config's directory stands in the printer config search.
pub fn bare_board_search(board_file: &Path, repo: &Path) -> Vec<PathBuf> {
    let dir = match board_file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    vec![dir, repo.join("configs/boards")]
}

/// The value of the `board` option for a board file: its id when it is a
/// file of `configs/boards` (the same text in every checkout), else the
/// absolute path.
pub fn board_option_value(board: &Board, board_file: &Path, repo: &Path) -> String {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let standard = repo
        .join("configs/boards")
        .join(format!("{}{FILE_SUFFIX}", board.id));
    if canon(board_file) == canon(&standard) {
        board.id.clone()
    } else {
        canon(board_file).display().to_string()
    }
}

/// The chip table row of a board, or why there is none.
pub fn target_of(board: &Board) -> Result<BuildTarget, String> {
    build_target(&board.mcu.chip).copied().ok_or_else(|| {
        format!(
            "board {}: mcu \"{}\" has no firmware crate (supported: {})",
            board.id,
            board.mcu.chip,
            kiseki_board::build_target::BUILD_TARGETS
                .iter()
                .map(|t| t.chip)
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// Board mode: a board and the `--config-node` layers on its generated config.
fn plan_board(args: &Args, at: &Where) -> Result<Plan, String> {
    // The board file: a path (has a separator or the suffix) or an id.
    let is_path = args.input.contains('/') || args.input.ends_with(".kdl");
    let board_file = if is_path {
        let p = PathBuf::from(&args.input);
        if p.is_absolute() { p } else { at.cwd.join(p) }
    } else {
        at.repo
            .join("configs/boards")
            .join(format!("{}{FILE_SUFFIX}", args.input))
    };
    if !board_file.is_file() {
        let ids = board_ids(&at.repo);
        return Err(if is_path {
            format!("no board file {}", board_file.display())
        } else {
            format!(
                "no board `{}` (no file {}); boards: {}",
                args.input,
                board_file.display(),
                ids.join(", ")
            )
        });
    }
    let board_file = std::fs::canonicalize(&board_file).unwrap_or(board_file);
    let board =
        Board::load_with_search_path(&board_file, &bare_board_search(&board_file, &at.repo))
            .map_err(|e| format!("board file {} does not load:\n{e}", board_file.display()))?;
    if board.info.simulated {
        return Err(format!(
            "board {} is marked `simulated #true`: it describes no real hardware (simulator \
             only) and cannot be built as firmware",
            board.id
        ));
    }
    if board.mcu.is_linux() {
        return Err(format!(
            "board {} is the Linux host itself: its device is a process that ks-printer starts, \
             there is no firmware to build",
            board.id
        ));
    }
    target_of(&board)?;

    crate::board::plan_board_config(args, at, &board, &board_file)
}

/// The rest of a plan once the board and the options are settled: chip row,
/// profile, options file, cargo command, paths. The board is resolved with
/// the choices the options state (`link`, `bootloader`, `flash-kib`:
/// `build_options::device_choices`), as the firmware build scripts resolve
/// it, so the plan's hash is the image's.
#[allow(clippy::too_many_arguments)]
pub fn assemble(
    args: &Args,
    at: &Where,
    build_board: BuildBoard,
    board: &Board,
    options: BuildOptions,
    copy_name: Option<String>,
    sources: Vec<String>,
) -> Result<Plan, String> {
    let target = target_of(board)?;
    // A motor group image's limit follows the grouping in force (its
    // build-time table): a hand-set bench limit is refused, as by the
    // firmware build script.
    if options.get(OptionKey::MotorGroups).is_some()
        && options.get(OptionKey::StepsPerTickLimit).is_some()
    {
        return Err(
            "`steps-per-tick-limit` with `motor-groups`: a motor group image's limit follows \
             the grouping in force (its build-time table); build the bench image without groups"
                .to_string(),
        );
    }
    let choices = kiseki_board::build_options::device_choices(&options)?;
    let device = board
        .resolve(&choices)
        .map_err(|e| format!("board {}: {e}", board.id))?;
    // A baud rate belongs to a UART link (the firmware build scripts refuse
    // it on any other as well).
    if let Some(v) = options.get(OptionKey::UartBaud)
        && !matches!(device.link.kind, kiseki_board::model::LinkKind::Uart(_))
    {
        return Err(format!(
            "uart-baud \"{v}\": link \"{}\" of board {} is not a UART link (only a UART link has a baud rate)",
            device.link.name, board.id
        ));
    }
    // The RP2040 image starts at the beginning of flash (the ROM boots it;
    // `fw/kiseki-fw-rp/build.rs` refuses an offset too): refused here so
    // that `plan` and the flash step never plan one.
    if target.family == kiseki_board::build_target::ChipFamily::Rp2040
        && device.mcu.app_offset() != 0
    {
        return Err(format!(
            "board {}: an RP2040 image starts at the beginning of flash; a bootloader offset \
             ({:#x}) is not built (use `bootloader \"none\"`)",
            board.id,
            device.mcu.app_offset()
        ));
    }
    let base_hash = device.build_hash();
    let profile = target.profile.profile(device.mcu.flash_kib);
    let link = device.link.name.clone();

    let options_text = options.render();
    let target_dir = target_dir(at);
    let options_path = target_dir
        .join("kiseki-build")
        .join(format!("options-{:016x}.kdl", fnv64(&options_text)));

    // The firmware crates have no default features: the chip feature is
    // always passed (`build_feature`: the crate's base feature when the
    // part fits it, so one die builds one image).
    let chip_feature = target.build_feature();
    let mut features = vec![chip_feature.to_string()];
    for f in &args.features {
        if f != chip_feature && !features.contains(f) {
            features.push(f.clone());
        }
    }
    let mut cargo_args: Vec<String> = [
        if args.clippy { "clippy" } else { "build" },
        "--profile",
        profile,
        "-p",
        target.crate_name(),
        "--target",
        target.target(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    cargo_args.push("--features".into());
    cargo_args.push(features.join(","));
    // `opt-level` (a bench option) is the cargo profile's level: the build
    // script checks the two agree, so the tool sets the profile's through
    // cargo's own `--config`, not through the caller's environment.
    if let Some(v) = options.get(OptionKey::OptLevel) {
        let toml = match v.trim() {
            "2" => "2",
            "s" => "\"s\"",
            "z" => "\"z\"",
            other => return Err(format!("--set opt-level={other}: expected 2, s or z")),
        };
        cargo_args.push("--config".into());
        cargo_args.push(format!("profile.{profile}.opt-level={toml}"));
    }
    // defmt reads DEFMT_LOG in every crate at macro expansion; the build
    // scripts check it against the `log` option (fw/README.md, "Logging").
    let log = options
        .log_on(device.mcu.window_kib())
        .map_err(|e| format!("board {}: {e}", board.id))?;
    let env_set = vec![
        (
            BUILD_OPTIONS_VAR.to_string(),
            options_path.display().to_string(),
        ),
        ("DEFMT_LOG".to_string(), defmt_log(log).to_string()),
    ];
    let elf = target_dir
        .join(target.target())
        .join(profile)
        .join(target.crate_name());
    let uf2 = (target.family == kiseki_board::build_target::ChipFamily::Rp2040 && !args.clippy)
        .then(|| elf.with_extension("uf2"));
    let extra: Vec<String> = args
        .features
        .iter()
        .map(|f| f.to_ascii_lowercase().replace('_', "-"))
        .collect();
    let build_hash = options.image_build_hash(base_hash, &extra);
    let bootloader = match options.get(OptionKey::Bootloader) {
        Some(v) => v.split('@').next().unwrap_or(v).trim().to_string(),
        None => match &device.mcu.bootloader {
            kiseki_board::model::Bootloader::None => "none".to_string(),
            kiseki_board::model::Bootloader::Kind { kind, .. } => kind.clone(),
        },
    };
    let offset = match options
        .get(OptionKey::Bootloader)
        .and_then(|v| v.split_once('@'))
    {
        Some((_, o)) => {
            let o = o.trim();
            let parsed = match o.strip_prefix("0x").or_else(|| o.strip_prefix("0X")) {
                Some(h) => u32::from_str_radix(&h.replace('_', ""), 16).ok(),
                None => o.parse().ok(),
            };
            // A malformed offset must not fall back to the board file's
            // offset in silence (review finding 17 of flash2).
            parsed.ok_or_else(|| {
                format!(
                    "the bootloader option's offset `{o}` cannot be parsed: write it as hex (`@0x2000`) or decimal (`@8192`)"
                )
            })?
        }
        None => device.mcu.app_offset(),
    };
    // Flash start: STM32 0x0800_0000 (RM0444 / RM0468 memory map), RP2040's
    // XIP window 0x1000_0000.
    let flash_base: u32 = if target.family == kiseki_board::build_target::ChipFamily::Rp2040 {
        0x1000_0000
    } else {
        0x0800_0000
    };
    let katapult_baud = if matches!(device.link.kind, kiseki_board::model::LinkKind::Uart(_))
        && bootloader == "katapult"
    {
        device.mcu.katapult_baud
    } else {
        None
    };
    let flash = FlashFacts {
        app_start: flash_base.saturating_add(offset),
        flash_end: flash_base.saturating_add(device.mcu.window_end_kib().saturating_mul(1024)),
        chip: device.mcu.chip.clone(),
        rp2040: target.family == kiseki_board::build_target::ChipFamily::Rp2040,
        bootloader,
        link_kind: match device.link.kind {
            kiseki_board::model::LinkKind::Usb { .. } => "usb",
            kiseki_board::model::LinkKind::Can { .. } => "can",
            kiseki_board::model::LinkKind::Uart(_) => "uart",
            kiseki_board::model::LinkKind::Process => "process",
        },
        // The rate the image runs its UART at: the flash step opens the
        // port at it (a value the option check refuses does not get here).
        uart_baud: matches!(device.link.kind, kiseki_board::model::LinkKind::Uart(_)).then(|| {
            options
                .get(OptionKey::UartBaud)
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(kiseki_board::build_options::UART_BAUD_DEFAULT)
        }),
        // Katapult's own rate, from the board file (a bootloader the
        // config's `bootloader` node or option names is the board's
        // Katapult only when it is a Katapult too).
        katapult_baud,
        // Both modes set the config's `link id=` afterwards.
        id: None,
        ..Default::default()
    };
    let no_status_led = board.status_led().is_none() && options.get(OptionKey::StatusPin).is_none();
    Ok(Plan {
        no_status_led,
        build_hash,
        copy_name: copy_name.unwrap_or_else(|| format!("{}-{link}", board.id)),
        sources,
        board_id: board.id.clone(),
        board_file: build_board.file,
        board_text: build_board.text,
        board_source: build_board.source,
        board_merge_reason: build_board.reason,
        link,
        target,
        profile,
        options,
        options_text,
        options_path,
        cargo_args,
        env_set,
        target_dir,
        elf,
        uf2,
        flash,
        config: None,
        prebuilt: false,
        test: None,
        frame_check: kiseki_fw_support::chip::stack_below_statics(&device.mcu.chip),
    })
}

impl Plan {
    /// The `merged:` line of `plan` when the build reads a merged copy of
    /// the board file, else empty.
    fn merged_line(&self) -> String {
        match &self.board_source {
            Some(_) => format!(
                "merged:   {} (the board with its `based-on` chain merged, because {}; the \
                 firmware build script reads bases beside the file only; written by a build)\n",
                self.board_file.display(),
                self.board_merge_reason
            ),
            None => String::new(),
        }
    }

    /// The decoded must-match word of the build hash (the `word:` line of
    /// `plan`; `kiseki_board::build_word`).
    fn word_text(&self) -> String {
        match kiseki_board::build_word::Word::decode(self.build_hash) {
            Some(w) => format!(
                "{} (config hash {:#010x})",
                w.describe(Some(&self.board_id), &[]),
                kiseki_board::build_word::config_hash(self.build_hash)
            ),
            None => "not in the current format".to_string(),
        }
    }

    /// The text `plan` shows.
    pub fn describe(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "board:    {} ({}), link {}\n",
            self.board_id,
            self.board_source
                .as_ref()
                .unwrap_or(&self.board_file)
                .display(),
            self.link
        ));
        s.push_str(&self.merged_line());
        s.push_str(&format!(
            "chip:     {} -> crate {}, target {}, chip feature {}, profile {}\n",
            self.target.chip,
            self.target.crate_name(),
            self.target.target(),
            self.target.build_feature(),
            self.profile
        ));
        s.push_str(&format!(
            "options:  {} (written by a build, not by `plan`)\n",
            self.options_path.display()
        ));
        for l in self.options_text.lines() {
            s.push_str(&format!("    {l}\n"));
        }
        s.push_str(&format!(
            "hash:     {:#018x} (the build hash the image reports, `BOARD_HASH`)\n",
            self.build_hash
        ));
        s.push_str(&format!("word:     {}\n", self.word_text()));
        if self.no_status_led {
            s.push_str("status LED: none (the board has no `led` and no status-pin)\n");
        }
        if self.frame_check {
            s.push_str(
                "checks:   stack frames after the link (fw/check-stack-frames.sh: the stack is below the statics; needs the Rust toolchain's llvm-tools)\n",
            );
        }
        if let Some(n) = self.ram_note() {
            s.push_str(&format!("ram:      {n}\n"));
        }
        if let Some(t) = &self.test {
            s.push_str(&format!("test:     {}\n", t.checks()));
            s.push_str(&format!("same as:  {}\n", t.same_as));
        }
        if let Some(c) = &self.config {
            s.push_str("config:   made by board mode:\n");
            s.push_str(c);
        }
        if !self.sources.is_empty() {
            s.push_str("derived from the config:\n");
            for l in &self.sources {
                s.push_str(&format!("    {l}\n"));
            }
        }
        s.push_str(&format!("command:  {}\n", self.command_line()));
        s.push_str(&format!("elf:      {}\n", self.elf.display()));
        if let Some(u) = &self.uf2 {
            s.push_str(&format!("uf2:      {}\n", u.display()));
        }
        s
    }

    /// A precise-ring image on a 20 KiB STM32F103: whether its event ring
    /// and merger fit beside the stack is known only after the link,
    /// which refuses an image that does not fit (`fw/kiseki-fw-stm32/
    /// build.rs`). `plan` cannot size the statics, so it says so up front
    /// (the Sovol Zero toolhead is refused, the SV08 toolhead fits).
    pub fn ram_note(&self) -> Option<&'static str> {
        let small =
            kiseki_fw_support::chip::ram(self.target.chip).is_some_and(|(_, kib)| kib <= 20);
        (self.frame_check
            && small
            && self.options.get(OptionKey::StepOutput) == Some("precise-ring"))
        .then_some(
            "step-output precise-ring on an STM32F103 with 20 KiB of RAM: the link decides whether its event ring and merger fit beside the stack, and refuses an image that does not (\"does not fit the RAM of this image; build it with burst\")",
        )
    }

    /// The features cargo is given (`--features`), the chip's first.
    pub fn cargo_features(&self) -> Vec<String> {
        let mut v = vec![self.target.build_feature().to_string()];
        if let Some(i) = self.cargo_args.iter().position(|a| a == "--features") {
            for f in self.cargo_args[i + 1].split(',') {
                if !v.iter().any(|x| x == f) {
                    v.push(f.to_string());
                }
            }
        }
        v
    }

    /// The `DEFMT_LOG` value of the build.
    pub fn defmt_log(&self) -> &str {
        self.env_set
            .iter()
            .find(|(k, _)| k == "DEFMT_LOG")
            .map_or("", |(_, v)| v.as_str())
    }

    /// What `options-file` prints: the file, and the variables and cargo
    /// flags that build with it.
    pub fn describe_options_file(&self, path: &Path) -> String {
        format!(
            "options:  {} (written)\nenv:      {BUILD_OPTIONS_VAR}={} DEFMT_LOG={}\ncargo:    --target {} --features {} --profile {}\n",
            path.display(),
            path.display(),
            self.defmt_log(),
            self.target.target(),
            self.cargo_features().join(","),
            self.profile
        )
    }

    /// The text `--dry-run` shows with a prebuilt image (`how`: `--elf` or
    /// `saved`): the board, chip, options and build hash the config resolves
    /// to, and the ELF; no build.
    pub fn describe_prebuilt(&self, how: &str) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "board:    {} ({}), link {}\n",
            self.board_id,
            self.board_source
                .as_ref()
                .unwrap_or(&self.board_file)
                .display(),
            self.link
        ));
        s.push_str(&self.merged_line());
        s.push_str(&format!(
            "chip:     {} (target {}, profile {})\n",
            self.target.chip,
            self.target.target(),
            self.profile
        ));
        s.push_str("options:  (resolved from the config; nothing is built)\n");
        for l in self.options_text.lines() {
            s.push_str(&format!("    {l}\n"));
        }
        s.push_str(&format!(
            "hash:     {:#018x} (the build hash the image must carry)\n",
            self.build_hash
        ));
        s.push_str(&format!("word:     {}\n", self.word_text()));
        if self.no_status_led {
            s.push_str("status LED: none (the board has no `led` and no status-pin)\n");
        }
        if let Some(c) = &self.config {
            s.push_str("config:   made by board mode:\n");
            s.push_str(c);
        }
        if !self.sources.is_empty() {
            s.push_str("derived from the config:\n");
            for l in &self.sources {
                s.push_str(&format!("    {l}\n"));
            }
        }
        s.push_str(&format!(
            "elf:      {} (prebuilt, {how})\n",
            self.elf.display()
        ));
        s
    }

    /// The command as a shell line (the environment it sets in front).
    pub fn command_line(&self) -> String {
        let env: Vec<String> = self
            .env_set
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        format!(
            "(cd fw && {} cargo {})",
            env.join(" "),
            self.cargo_args.join(" ")
        )
    }
}

#[cfg(test)]
mod tests {
    /// The flags refused without `--device` are the ones whose mention in a
    /// pre-check's help `kiseki-flash` turns into "only with --device".
    #[test]
    fn one_board_flags_are_kiseki_flash_s() {
        let all = crate::args::FlashArgs {
            method: Some("probe-rs".into()),
            port: Some("p".into()),
            probe: Some("1:2".into()),
            allow_link_change: true,
            force_firmware_change: true,
            dead_board: true,
            usb_path: Some("1-1".into()),
            uf2_dir: Some("d".into()),
            katapult_uuid: Some([0; 6]),
            ..Default::default()
        };
        let mut got = super::one_board_flags(&all);
        got.sort_unstable();
        let mut want = kiseki_flash::ONE_BOARD_FLAGS.to_vec();
        want.sort_unstable();
        assert_eq!(got, want);
    }
}
