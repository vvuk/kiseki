// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw` (`cargo fw`, alias of `run -q -p kiseki-fwbuild --`): see the crate docs.

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]

use kiseki_fwbuild::{args, bundle, flash, plan, printer, remote, run, saved, source};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

/// Print a failure: its first line red, the rest as it is, then what was
/// left alone (once, from the failure, instead of in every message), then
/// `Failed.` ([`kiseki_term`]; the streams are stderr's).
fn report(message: &kiseki_term::Message, nothing: Option<&str>) {
    use kiseki_term::Term as _;
    let mut t = kiseki_term::StdTerm::stderr();
    t.message(message);
    if let Some(line) = nothing {
        t.line(line);
    }
    t.line(&format!("\n{}", kiseki_term::failure("Failed.")));
}

/// What a failed run ends with: the exit code, the message and what was
/// left alone.
type Exit = (u8, Box<kiseki_term::Message>, Option<&'static str>);

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // No arguments: the help, exit 2. Help and version are clap's; any
    // other error is reported by `args::parse` below (exit 1).
    if argv.is_empty() {
        use clap::CommandFactory as _;
        let _ = args::Cli::command().print_help();
        return ExitCode::from(2);
    }
    if let Err(e) = args::cli(&argv) {
        use clap::error::ErrorKind as K;
        if matches!(e.kind(), K::DisplayHelp | K::DisplayVersion) {
            let _ = e.print();
            return ExitCode::from(u8::try_from(e.exit_code()).unwrap_or(2));
        }
    }
    match go(&argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, e, nothing)) => {
            // A closed terminal (SIGHUP) must not turn the exit code into a
            // panic's 101: the write's error is ignored.
            report(&e, nothing);
            ExitCode::from(code)
        }
    }
}

/// Exit 1 for a build error; the flash step's own codes (1 failed after
/// touching the board, 2 refused before touching it, 3 left in a bootloader).
fn go(argv: &[String]) -> Result<(), Exit> {
    build(argv)?.map_or(Ok(()), |fp| {
        let mut env = kiseki_flash::SystemEnv::new(kiseki_time::Clock::real());
        match kiseki_flash::flash(&fp, &mut env) {
            Ok(line) => {
                let _ = writeln!(kiseki_term::stdout(), "{line}");
                Ok(())
            }
            Err(f) => Err((f.kind as u8, f.message, f.nothing)),
        }
    })
}

/// Parse, plan, print or build; the flash plan when `flash` or `debug-run` remains
/// to run.
fn build(argv: &[String]) -> Result<Option<kiseki_flash::FlashPlan>, Exit> {
    build_inner(argv).map_err(|e| match e {
        Stop::Build(m) => (1, Box::new(m.into()), None),
        Stop::Flash(f) => (f.kind as u8, f.message, f.nothing),
    })
}

enum Stop {
    Build(String),
    Flash(kiseki_flash::Failure),
}

impl From<String> for Stop {
    fn from(m: String) -> Self {
        Stop::Build(m)
    }
}

/// fw/ and configs/: beside the binary in a release package, else the
/// checkout this tool was built from. Returns the tree's root
/// (canonical) and the package root when it runs from one.
fn tree() -> Result<(PathBuf, Option<PathBuf>), String> {
    let exe = std::env::current_exe().ok();
    let built_from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let package = plan::package_root(exe.as_deref());
    let repo = package.clone().unwrap_or_else(|| built_from.clone());
    if !repo.join("fw").is_dir() {
        return Err(format!(
            "no fw/ and configs/ beside this binary ({}/..), and the checkout it was built in ({}) is not here; \
             run the ks-fw of an unpacked release package (symlink it, do not copy it)",
            exe.as_deref()
                .and_then(std::path::Path::parent)
                .unwrap_or(std::path::Path::new("."))
                .display(),
            built_from.display()
        ));
    }
    let repo = std::fs::canonicalize(&repo).map_err(|e| format!("{}: {e}", repo.display()))?;
    Ok((repo, package))
}

/// The firmware source id of the tree at `repo` ([`source::compute`]).
fn source_id(repo: &std::path::Path) -> Result<String, String> {
    source::compute(repo)
        .map(|s| s.id)
        .map_err(|e| format!("the firmware source id cannot be computed: {e}"))
}

/// `source-id [--files]`: the id of the tree this tool builds from, and
/// with `files` one `<sha256> <path>` line per file.
fn print_source_id(files: bool) -> Result<(), String> {
    let (repo, _) = tree()?;
    let s = source::compute(&repo)
        .map_err(|e| format!("the firmware source id cannot be computed: {e}"))?;
    let mut out = kiseki_term::stdout();
    let _ = writeln!(out, "{}", s.id);
    if files {
        for f in &s.files {
            let _ = writeln!(out, "{} {}", f.sha256, f.path);
        }
    }
    Ok(())
}

fn build_inner(argv: &[String]) -> Result<Option<kiseki_flash::FlashPlan>, Stop> {
    if let Ok(c) = args::cli(argv)
        && let args::Command::SourceId(s) = c.command
    {
        return print_source_id(s.files).map(|()| None).map_err(Stop::from);
    }
    let mut a = args::parse(argv)?;
    plan::check_env(std::env::vars())?;
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    match &a.remote {
        Some(args::Remote::Import { file, origin }) => {
            return import_zip(file, origin.as_deref(), &cwd).map(|()| None);
        }
        Some(args::Remote::Build(zip)) => {
            return build_from_request(zip, &a, &cwd).map(|()| None);
        }
        Some(args::Remote::Printer { url, token_file }) => {
            return build_for_printer(url, token_file.as_deref(), a.out.as_deref(), &cwd)
                .map(|()| None);
        }
        _ => {}
    }
    if let Some(note) = a.resolve_config(&|k| std::env::var(k).ok(), &|p| p.is_file())? {
        warn(&note);
    }
    if a.remote == Some(args::Remote::Request) {
        return write_request(&a, &cwd).map(|()| None);
    }
    if let Some(elf) = &a.elf {
        return flash_only(&a, &cwd, elf);
    }
    let (repo, package) = tree()?;
    let out = a.out.as_ref().map(|d| {
        let d = PathBuf::from(d);
        if d.is_absolute() { d } else { cwd.join(d) }
    });
    // The package's release (`firmware-builds/<YYYYMMDD>-<id>/` in the data
    // directory, [`data_dir`]); a package without
    // a readable RELEASE builds as a checkout does, saving nothing.
    let release = match &package {
        Some(_) if !a.clippy && a.options_file.is_none() && (a.flash.is_some() || !a.print) => {
            match saved::release(&repo) {
                Ok(r) => Some(r),
                Err(e) => {
                    warn(&format!("{e}: built images are not saved"));
                    None
                }
            }
        }
        _ => None,
    };
    // The firmware source id of the saved images' keys; a package whose id
    // cannot be computed builds as a checkout does, saving nothing.
    let (release, source) = match release.map(|r| (source_id(&repo), r)) {
        Some((Ok(s), r)) => (Some(r), Some(s)),
        Some((Err(e), _)) => {
            warn(&format!("{e}: built images are not saved"));
            (None, None)
        }
        None => (None, None),
    };
    // `build`, `plan` and `clippy` of a printer config without --device:
    // every device (K-761).
    let probe_at = plan::Where {
        repo: repo.clone(),
        cwd: cwd.clone(),
        target_dir: None,
    };
    if plan::is_every_device(&a, &probe_at)? {
        return every_device(&a, probe_at, out.as_deref(), release.as_ref()).map(|()| None);
    }
    // `flash` of a printer config without --device: every device (K-735);
    // with exactly one to write, that one as with --device.
    if let Some(names) = flash_devices(&a, &probe_at)? {
        if names.len() > 1 {
            return flash_every(&a, probe_at, out.as_deref(), release.as_ref(), &names)
                .map(|()| None);
        }
        a.device = names.into_iter().next();
    }
    // A package's saved image of exactly this build: flashed as `--elf`
    // would flash it, no cargo (nothing of the key depends on the target
    // directory, so the plan is made without asking cargo for it).
    let mut save_to = None;
    if let (Some(f), Some(rel), Some(src)) = (&a.flash, &release, &source) {
        let probe = plan::plan(
            &a,
            &plan::Where {
                repo: repo.clone(),
                cwd: cwd.clone(),
                target_dir: None,
            },
        )?;
        let found = match a.force_rebuild {
            true => saved::Found::Nothing,
            false => saved::lookup(&data_dir(), rel, src, &probe),
        };
        // A miss where nothing can build: refused before anything is
        // touched, with how to build on another machine.
        if !matches!(found, saved::Found::Hit(_)) && !run::cargo_available() {
            let line = match a.force_rebuild {
                true => forced_line(&a),
                false => miss_line(&probe, rel, &found),
            };
            return Err(no_toolchain(&a, &[line]));
        }
        match found {
            saved::Found::Hit(path) => {
                let line = using_line(&path);
                if let (Some(dir), false) = (&out, a.print) {
                    for to in saved::copy_out(&path, dir, &probe.copy_name)? {
                        let _ = writeln!(kiseki_term::stdout(), "copy: {}", to.display());
                    }
                }
                let p = plan::into_prebuilt(probe, path);
                return flash_prebuilt(&a, f, p, "saved", &line);
            }
            saved::Found::Stale(path, why) => warn(&format!(
                "{} is not this build's image ({why}): rebuilding",
                saved::shown(&path)
            )),
            saved::Found::Nothing => {}
        }
        save_to = Some(saved::elf_path(&data_dir(), rel, &probe));
    }
    warn_removed();
    let at = plan::Where {
        repo: repo.clone(),
        cwd: cwd.clone(),
        target_dir: Some(run::target_dir(&repo)?),
    };
    let p = plan::plan(&a, &at)?;
    if let Some(f) = &a.options_file {
        let path = cwd.join(f);
        run::write_options_to(&p, &path)?;
        let _ = write!(kiseki_term::stdout(), "{}", p.describe_options_file(&path));
        return Ok(None);
    }
    let fp = match &a.flash {
        Some(f) => Some(flash::plan(&p, f).map_err(Stop::Flash)?),
        None => None,
    };
    if a.print {
        let _ = write!(kiseki_term::stdout(), "{}", p.describe());
        if let Some(to) = &save_to {
            let _ = writeln!(
                kiseki_term::stdout(),
                "saved:    {}: built and saved as {}",
                if a.force_rebuild {
                    "--force-rebuild".to_string()
                } else {
                    "none of this build".to_string()
                },
                saved::shown(to)
            );
        }
        if let Some(fp) = &fp {
            let _ = write!(kiseki_term::stdout(), "{}", fp.describe());
        }
        return Ok(None);
    }
    if fp.is_some() {
        let _ = writeln!(
            kiseki_term::stdout(),
            "{}",
            kiseki_term::banner("Firmware Tool")
        );
        let _ = writeln!(
            kiseki_term::stdout(),
            "image: {}",
            kiseki_term::bold(p.elf.display())
        );
        let _ = writeln!(
            kiseki_term::stdout(),
            "build hash: {}",
            kiseki_term::bold(format!("{:#018x}", p.build_hash))
        );
    }
    run::run(&p, &repo, out.as_deref())?;
    // Every image a package builds is saved (`build`, `flash`, `debug-run`); a
    // failed save leaves the build good: a warning, and the flash goes on.
    if let (Some(rel), Some(src)) = (&release, &source) {
        let info = saved::info_lines(&repo, Some(rel));
        match saved::save(&data_dir(), rel, src, &info, &p) {
            Ok(files) => {
                for f in files {
                    let _ = writeln!(kiseki_term::stdout(), "saved: {}", saved::shown(&f));
                }
            }
            Err(e) => warn(&format!("the image was not saved: {e}")),
        }
    }
    Ok(fp)
}

/// The caller's build-shaping variables cargo does not get, said once.
fn warn_removed() {
    let removed = plan::shaping_removed(std::env::vars());
    if !removed.is_empty() {
        warn(&format!(
            "removed from cargo's environment (the build takes its flags from fw/.cargo/config.toml only): {}",
            removed.join(", ")
        ));
    }
}

/// `build`, `plan` or `clippy` of a printer config without `--device`
/// (K-761): every device of the config in turn, in the config's order
/// ([`printer::plan_every`]: all planned first, skipped devices named). A
/// failed build (or save) stops the rest. `build` saves each image as `saved::save_in`
/// names it: in `out` when given (only there), else in the package's
/// release directory; with neither (a checkout) it is refused before
/// anything else.
fn every_device(
    a: &args::Args,
    probe: plan::Where,
    out: Option<&std::path::Path>,
    release: Option<&saved::Release>,
) -> Result<(), Stop> {
    let building = !a.print && !a.clippy;
    let dest = match building {
        true => Some(destination(a, &probe, out, release)?),
        false => None,
    };
    let source = match building {
        true => Some(source_id(&probe.repo)?),
        false => None,
    };
    warn_removed();
    let at = plan::Where {
        target_dir: Some(run::target_dir(&probe.repo)?),
        ..probe
    };
    let plans = printer::plan_every(a, &at)?;
    let shown = |f: &std::path::Path| match out {
        Some(_) => f.display().to_string(),
        None => saved::shown(f),
    };
    let n = plans.len();
    let mut done: Vec<&str> = Vec::new();
    let mut info: Option<Vec<String>> = None;
    for (i, (d, p)) in plans.iter().enumerate() {
        let head = format!("device {} ({} of {n})", d.name, i + 1);
        let Some(p) = p else {
            let why = d.skip.as_deref().unwrap_or_default();
            let _ = writeln!(
                kiseki_term::stdout(),
                "{}: skipped: {why}",
                kiseki_term::bold(&head)
            );
            continue;
        };
        let _ = writeln!(
            kiseki_term::stdout(),
            "{}: board {}",
            kiseki_term::bold(&head),
            p.board_id
        );
        if a.print {
            let _ = write!(kiseki_term::stdout(), "{}", p.describe());
            continue;
        }
        let failed = |e: String| -> Stop {
            let mut m = printer::naming(&d.name, e);
            if !done.is_empty() {
                m.push_str(&format!("\ndone before it: {}", done.join(", ")));
            }
            let rest: Vec<&str> = plans[i + 1..]
                .iter()
                .filter(|(_, p)| p.is_some())
                .map(|(d, _)| d.name.as_str())
                .collect();
            if !rest.is_empty() {
                m.push_str(&format!("\nnot built: {}", rest.join(", ")));
            }
            m.into()
        };
        run::run(p, &at.repo, None).map_err(failed)?;
        if let (Some(dir), Some(src)) = (&dest, &source) {
            let info = info.get_or_insert_with(|| saved::info_lines(&at.repo, release));
            for f in saved::save_in(dir, src, info, p).map_err(failed)? {
                let _ = writeln!(kiseki_term::stdout(), "saved: {}", shown(&f));
            }
        }
        done.push(&d.name);
    }
    if !a.print {
        let what = if a.clippy { "checked" } else { "built" };
        let _ = match &dest {
            Some(dir) => writeln!(
                kiseki_term::stdout(),
                "{what} {} of {n} devices ({}) into {}",
                done.len(),
                done.join(", "),
                dir.display()
            ),
            None => writeln!(
                kiseki_term::stdout(),
                "{what} {} of {n} devices ({})",
                done.len(),
                done.join(", ")
            ),
        };
    }
    Ok(())
}

/// Where `build` (K-761) and `flash` (K-735) without `--device` put every
/// device's image ([`saved::save_in`] names): `out` when given (only
/// there), else the package's release directory. A checkout without `out`
/// is refused before anything builds, after the config is loaded and
/// planned (no cargo needed), so a bad path or a config with nothing to
/// build is reported as that.
fn destination(
    a: &args::Args,
    probe: &plan::Where,
    out: Option<&std::path::Path>,
    release: Option<&saved::Release>,
) -> Result<PathBuf, Stop> {
    match (out, release) {
        (Some(d), _) => Ok(d.to_path_buf()),
        (None, Some(r)) => Ok(saved::dir(&data_dir(), r)),
        (None, None) => {
            printer::plan_every(a, probe)?;
            let (cmd, does, one) = match a.flash {
                Some(_) => ("flash", "builds and flashes", "to flash"),
                None => ("build", "builds", "to build"),
            };
            Err(format!(
                "`{cmd}` without --device {does} every device of {} and needs a directory for \
                 the images: give --out DIR (or --device NAME {one} one device as before)",
                a.input
            )
            .into())
        }
    }
}

/// `flash` of a printer config without `--device` (K-735): the devices it
/// writes (the config's, simulated ones left out), or `None` for any other
/// command.
fn flash_devices(a: &args::Args, at: &plan::Where) -> Result<Option<Vec<String>>, Stop> {
    if !plan::is_flash_every(a, at)? {
        return Ok(None);
    }
    Ok(Some(
        printer::every_device(a, at)?
            .into_iter()
            .filter(|d| d.skip.is_none())
            .map(|d| d.name)
            .collect(),
    ))
}

/// The refusal of `flags` (each for one board) by `flash` without
/// `--device` of a config with several devices.
fn needs_device(a: &args::Args, names: &[String], flags: &[&str]) -> Stop {
    Stop::Build(format!(
        "`flash` without --device flashes every device of {} ({}); {} {} for one board: \
         give --device NAME",
        a.input,
        names.join(", "),
        flags.join(", "),
        if flags.len() == 1 { "is" } else { "are" }
    ))
}

/// `flash` of a printer config without `--device` and more than one device
/// to write (K-735), in three stages. Before anything builds: the flags
/// for one board refused, the destination resolved ([`destination`]),
/// every device planned with its flash plan (the refusals that need no
/// board). Then every image built (or a package's saved one taken) and
/// saved in the destination right after its build (cargo's target file is
/// shared between devices of one chip); a failure stops before any board is
/// touched. Then [`kiseki_flash::flash_every`] from the saved copies:
/// every device pre-checked, then each flashed in turn, CAN devices first,
/// stopping at the first failure. `--dry-run` prints every device's build
/// and flash plan in that order.
fn flash_every(
    a: &args::Args,
    probe: plan::Where,
    out: Option<&std::path::Path>,
    release: Option<&saved::Release>,
    names: &[String],
) -> Result<(), Stop> {
    let Some(f) = &a.flash else {
        return Err(Stop::Build("flash_every without flash".into()));
    };
    let named = plan::one_board_flags(f);
    if !named.is_empty() {
        return Err(needs_device(a, names, &named));
    }
    let dest = destination(a, &probe, out, release)?;
    let source = source_id(&probe.repo)?;
    // A package's saved image of exactly this build is used (not with
    // --out, whose images are always built, nor --force-rebuild).
    let reuse = match (out, release) {
        (None, Some(r)) if !a.force_rebuild => Some(r),
        _ => None,
    };
    // Planned first without cargo (nothing of a key depends on the target
    // directory): when every image is saved, cargo is never asked; a miss
    // without cargo is refused here, before anything is touched.
    let unplaced = printer::plan_every(a, &probe)?;
    // The saved images found, by stem: when every image is saved, these
    // are the ones flashed (a second lookup could miss, and the plans made
    // without cargo's target directory must never reach cargo).
    let mut hits: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut misses: Vec<String> = Vec::new();
    if let Some(r) = reuse {
        for p in unplaced.iter().filter_map(|(_, p)| p.as_ref()) {
            match saved::lookup(&data_dir(), r, &source, p) {
                saved::Found::Hit(path) => {
                    hits.insert(saved::file_stem(p), path);
                }
                found => misses.push(miss_line(p, r, &found)),
            }
        }
    } else if release.is_some() {
        misses.push(forced_line(a));
    }
    let all_saved = misses.is_empty() && reuse.is_some();
    let (at, plans) = if all_saved {
        (probe, unplaced)
    } else {
        if !run::cargo_available() && release.is_some() {
            return Err(no_toolchain(a, &misses));
        }
        warn_removed();
        let at = plan::Where {
            target_dir: Some(run::target_dir(&probe.repo)?),
            ..probe
        };
        let plans = printer::plan_every(a, &at)?;
        (at, plans)
    };
    for (d, p) in &plans {
        if p.is_none() {
            let why = d.skip.as_deref().unwrap_or_default();
            let _ = writeln!(
                kiseki_term::stdout(),
                "{}: skipped: {why}",
                kiseki_term::bold(format!("device {}", d.name))
            );
        }
    }
    let staged: Vec<(&str, &plan::Plan)> = plans
        .iter()
        .filter_map(|(d, p)| p.as_ref().map(|p| (d.name.as_str(), p)))
        .collect();
    let named_failure = |name: &str, mut e: kiseki_flash::Failure| {
        e.message = Box::new((*e.message).prefixed(&format!("device `{name}`")));
        Stop::Flash(e)
    };
    // The refusals that need no board, for every device, before anything
    // builds.
    let fps = staged
        .iter()
        .map(|(name, p)| flash::plan_every(p, f).map_err(|e| named_failure(name, e)))
        .collect::<Result<Vec<_>, _>>()?;
    let order = kiseki_flash::flash_order(&fps);
    let n = staged.len();
    let saved_image = |p: &plan::Plan| {
        if all_saved {
            return hits.get(&saved::file_stem(p)).cloned().ok_or(None);
        }
        match reuse.map(|r| saved::lookup(&data_dir(), r, &source, p)) {
            Some(saved::Found::Hit(path)) => Ok(path),
            Some(saved::Found::Stale(path, why)) => Err(Some((path, why))),
            _ => Err(None),
        }
    };
    let head = |k: usize, name: &str, p: &plan::Plan| {
        let _ = writeln!(
            kiseki_term::stdout(),
            "{}: board {}",
            kiseki_term::bold(format!("device {name} ({} of {n})", k + 1)),
            p.board_id
        );
    };
    let order_names: Vec<&str> = order.iter().map(|&i| staged[i].0).collect();
    if a.print {
        for (k, &i) in order.iter().enumerate() {
            let (name, p) = staged[i];
            head(k, name, p);
            let fp = match saved_image(p) {
                Ok(path) => {
                    let _ = writeln!(kiseki_term::stdout(), "{}", using_line(&path));
                    let pp = plan::into_prebuilt(p.clone(), path);
                    let _ = write!(kiseki_term::stdout(), "{}", pp.describe_prebuilt("saved"));
                    flash::plan_every(&pp, f).map_err(|e| named_failure(name, e))?
                }
                Err(_) => {
                    let _ = write!(kiseki_term::stdout(), "{}", p.describe());
                    let _ = writeln!(
                        kiseki_term::stdout(),
                        "saved:    built and saved as {}, flashed from there",
                        dest.join(format!("{}.elf", saved::file_stem(p))).display()
                    );
                    fps[i].clone()
                }
            };
            let _ = write!(kiseki_term::stdout(), "{}", fp.describe());
        }
        let _ = writeln!(
            kiseki_term::stdout(),
            "flash order: {} (CAN devices first); every device is built, then checked, before the first is written",
            order_names.join(", ")
        );
        return Ok(());
    }
    let _ = writeln!(
        kiseki_term::stdout(),
        "{}",
        kiseki_term::banner("Firmware Tool")
    );
    // Stage 1: every image, saved where it is flashed from.
    let mut ready: Vec<plan::Plan> = Vec::with_capacity(n);
    let mut info: Option<Vec<String>> = None;
    for (k, (name, p)) in staged.iter().enumerate() {
        head(k, name, p);
        let failed = |e: String| -> Stop {
            let mut m = printer::naming(name, e);
            if k > 0 {
                let before: Vec<&str> = staged[..k].iter().map(|(n, _)| *n).collect();
                m.push_str(&format!("\nbuilt before it: {}", before.join(", ")));
            }
            if k + 1 < n {
                let rest: Vec<&str> = staged[k + 1..].iter().map(|(n, _)| *n).collect();
                m.push_str(&format!("\nnot built: {}", rest.join(", ")));
            }
            m.push_str("\nno device was flashed");
            m.into()
        };
        let elf = match saved_image(p) {
            Ok(path) => {
                let _ = writeln!(kiseki_term::stdout(), "{}", using_line(&path));
                path
            }
            Err(_) if all_saved => {
                // Not reachable (every stem was found above); never a cargo
                // build of a plan made without its target directory.
                return Err(failed("its saved image is gone: run flash again".into()));
            }
            Err(stale) => {
                if let Some((path, why)) = stale {
                    warn(&format!(
                        "{} is not this build's image ({why}): rebuilding",
                        saved::shown(&path)
                    ));
                }
                run::run(p, &at.repo, None).map_err(failed)?;
                let info = info.get_or_insert_with(|| saved::info_lines(&at.repo, release));
                let files = saved::save_in(&dest, &source, info, p).map_err(failed)?;
                for file in &files {
                    let shown = match out {
                        Some(_) => file.display().to_string(),
                        None => saved::shown(file),
                    };
                    let _ = writeln!(kiseki_term::stdout(), "saved: {shown}");
                }
                files
                    .into_iter()
                    .find(|f| f.extension().is_some_and(|e| e == "elf"))
                    .ok_or_else(|| failed("no ELF saved".into()))?
            }
        };
        ready.push(plan::into_prebuilt((*p).clone(), elf));
    }
    // Stages 2 and 3: every device checked, then each written.
    let fps = ready
        .iter()
        .zip(&staged)
        .map(|(p, (name, _))| {
            let mut fp = flash::plan_every(p, f).map_err(|e| named_failure(name, e))?;
            fp.request.staged = true;
            Ok::<_, Stop>(fp)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut env = kiseki_flash::SystemEnv::new(kiseki_time::Clock::real());
    let done = kiseki_flash::flash_every(&fps, &mut env).map_err(Stop::Flash)?;
    let _ = writeln!(
        kiseki_term::stdout(),
        "\nFlashed {} devices: {}",
        done.len(),
        order_names.join(", ")
    );
    Ok(())
}

/// Why a device has no saved image to flash: the line of the refusal a
/// printer without cargo gives.
fn miss_line(p: &plan::Plan, rel: &saved::Release, found: &saved::Found) -> String {
    let device = p.flash.device.as_deref().unwrap_or("main");
    match found {
        saved::Found::Stale(path, why) => format!(
            "no saved image of this build (device {device}, build hash {:#018x}): {} was made \
             for another config or options ({why})",
            p.build_hash,
            saved::shown(path)
        ),
        _ => format!(
            "no saved image of this build (device {device}, build hash {:#018x}) in {}/",
            p.build_hash,
            saved::dir(&data_dir(), rel).display()
        ),
    }
}

/// Why `flash` builds although an image may be saved: `--force-rebuild`,
/// or (every device) `--out DIR`.
fn forced_line(a: &args::Args) -> String {
    let flag = if a.force_rebuild {
        "--force-rebuild"
    } else {
        "--out DIR"
    };
    format!(
        "`flash` with {flag} always builds (saved images are not used): leave it out to flash saved images"
    )
}

/// The refusal of `flash` on a miss where no cargo can build: what is
/// missing and how to build it on another machine.
fn no_toolchain(a: &args::Args, misses: &[String]) -> Stop {
    Stop::Build(format!(
        "{}\nand there is no Rust toolchain here (no cargo) to build {}. Build on another machine:\n  \
         ks-fw build-request --config {} --out req.zip\n  \
         then on a machine with Rust and the same release: ks-fw build req.zip --out images.zip\n  \
         and here: ks-fw import images.zip, then flash again",
        misses.join("\n"),
        if misses.len() == 1 { "it" } else { "them" },
        a.input
    ))
}

/// The data directory saved images live in ([`kiseki_config::data_dir`]:
/// `$KISEKI_DATA`, else `$XDG_DATA_HOME/kiseki`, else
/// `~/.local/share/kiseki`).
fn data_dir() -> PathBuf {
    kiseki_config::data_dir()
}

/// `path` relative to `cwd` unless absolute.
fn absolute(cwd: &std::path::Path, path: &str) -> PathBuf {
    let p = PathBuf::from(path);
    if p.is_absolute() { p } else { cwd.join(p) }
}

/// The package's release, when this runs from a package with a readable
/// `RELEASE` (a warning otherwise).
fn package_release(repo: &std::path::Path, package: Option<&PathBuf>) -> Option<saved::Release> {
    package?;
    saved::release(repo).map_err(|e| warn(&e)).ok()
}

/// `build-request`: every device of the printer config planned (no
/// cargo), the request zip written to `--out`.
fn write_request(a: &args::Args, cwd: &std::path::Path) -> Result<(), Stop> {
    let (repo, package) = tree()?;
    let release = package_release(&repo, package.as_ref());
    let source = source_id(&repo)?;
    let at = plan::Where {
        repo: repo.clone(),
        cwd: cwd.to_path_buf(),
        target_dir: None,
    };
    let plans: Vec<(String, Result<plan::Plan, String>)> = match &a.device {
        Some(d) => vec![(d.clone(), Ok(plan::plan(a, &at)?))],
        None => printer::plan_every(a, &at)?
            .into_iter()
            .map(|(d, p)| (d.name, p.ok_or_else(|| d.skip.unwrap_or_default())))
            .collect(),
    };
    let config = std::path::Path::new(&a.input)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let rel = remote::release_name(release.as_ref());
    let req = remote::make_request(&plans, &source, &rel, &config)?;
    let bytes = req.to_zip()?;
    let out = absolute(cwd, a.out.as_deref().unwrap_or("request.zip"));
    let mut o = kiseki_term::stdout();
    let n = plans.len();
    for (i, (name, p)) in plans.iter().enumerate() {
        let head = kiseki_term::bold(format!("device {name} ({} of {n})", i + 1));
        let _ = match p {
            Ok(p) => writeln!(
                o,
                "{head}: board {}, build hash {:#018x}",
                p.board_id, p.build_hash
            ),
            Err(why) => writeln!(o, "{head}: skipped: {why}"),
        };
    }
    bundle::write_file(&out, &bytes)?;
    let shown = out.display();
    let _ = writeln!(
        o,
        "wrote {shown}: {} device{} of {config}, firmware source {} (release {rel})\n\
         next: copy it to a machine with Rust and a ks-fw of the same release, run there\n  \
         ks-fw build {} --out images.zip\n\
         then copy images.zip back here and run\n  ks-fw import images.zip",
        req.devices.len(),
        if req.devices.len() == 1 { "" } else { "s" },
        &source[..12],
        out.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(())
}

/// `build <request zip> --out FILE` on a machine with Rust: the request
/// checked and every device planned before cargo runs, every device
/// built, then the images zip written (none when any device fails).
fn build_from_request(zip: &str, a: &args::Args, cwd: &std::path::Path) -> Result<(), Stop> {
    let path = absolute(cwd, zip);
    let z = bundle::read(&path)?;
    if z.kind == bundle::Kind::Images {
        return Err(format!(
            "{zip} is an images zip (built from a request): store it on the printer with \
             `ks-fw import {zip}`"
        )
        .into());
    }
    let built = build_request(zip, &z, cwd, "no images zip was written")?;
    let out = absolute(cwd, a.out.as_deref().unwrap_or("images.zip"));
    bundle::write_file(&out, &built.zip)?;
    let n = built.images;
    let _ = writeln!(
        kiseki_term::stdout(),
        "wrote {}: {n} image{}\nnext: copy it to the printer and run there\n  ks-fw import {}\nthen ks-fw flash uses them",
        out.display(),
        if n == 1 { "" } else { "s" },
        out.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(())
}

/// A request built: the images zip, its image count and the printer
/// config the request names.
struct Built {
    zip: Vec<u8>,
    images: usize,
    config: String,
}

/// The build of a request zip read as `z` (named `label` in messages):
/// one implementation for `build <request zip>` and `build --printer`.
/// The firmware source is compared and every device planned before cargo
/// runs; every device is built; a failure names the device and ends with
/// `nothing` (what was not done).
fn build_request(
    label: &str,
    z: &bundle::Zip,
    cwd: &std::path::Path,
    nothing: &str,
) -> Result<Built, Stop> {
    let req = bundle::Request::parse(z).map_err(|e| format!("{label}: {e}"))?;
    let (repo, package) = tree()?;
    let release = package_release(&repo, package.as_ref());
    let rel = remote::release_name(release.as_ref());
    let source = source_id(&repo)?;
    if req.source != source {
        return Err(format!(
            "{}\n{nothing}",
            remote::other_source(
                "the request is for",
                &req.source,
                &format!("{} on the printer", req.release),
                &source,
                &rel,
            )
        )
        .into());
    }
    let at = plan::Where {
        repo: repo.clone(),
        cwd: cwd.to_path_buf(),
        target_dir: Some(run::target_dir(&repo)?),
    };
    let plans = remote::plan_request(&req, &source, &rel, &at)?;
    warn_removed();
    let configs = run::cargo_configs_outside(&repo);
    if !configs.is_empty() {
        warn(&format!(
            "cargo also reads {} (outside the firmware source): profile or target settings there \
             change the images without changing their keys",
            configs
                .iter()
                .map(|c| c.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut o = kiseki_term::stdout();
    let _ = writeln!(
        o,
        "request {label}: {} device{} of {} (release {} on the printer)",
        plans.len(),
        if plans.len() == 1 { "" } else { "s" },
        req.config,
        req.release
    );
    for (d, why) in &req.skipped {
        let _ = writeln!(
            o,
            "{}: skipped on the printer: {why}",
            kiseki_term::bold(format!("device {d}"))
        );
    }
    let info = saved::info_lines(&repo, release.as_ref());
    let n = plans.len();
    let mut images = Vec::with_capacity(n);
    for (i, dp) in plans.iter().enumerate() {
        let _ = writeln!(
            o,
            "{}: board {}",
            kiseki_term::bold(format!("device {} ({} of {n})", dp.device, i + 1)),
            dp.plan.board_id
        );
        let failed = |e: String| -> Stop {
            let mut m = printer::naming(&dp.device, e);
            m.push('\n');
            m.push_str(nothing);
            m.into()
        };
        run::run(&dp.plan, &repo, None).map_err(failed)?;
        // Read right after its build: devices of one chip share cargo's
        // target file.
        images.push(remote::image_of(dp, &info).map_err(failed)?);
    }
    let zip = bundle::Images {
        source,
        release: rel,
        images,
    }
    .to_zip()?;
    Ok(Built {
        zip,
        images: n,
        config: req.config,
    })
}

/// `build --printer URL [--token-file FILE] [--out FILE]`: the daemon's
/// request fetched, built as `build <request zip>` builds it, the images
/// zip uploaded once (nothing when any device fails), the daemon's result
/// per image printed.
fn build_for_printer(
    url: &str,
    token_file: Option<&str>,
    out: Option<&str>,
    cwd: &std::path::Path,
) -> Result<(), Stop> {
    let p = kiseki_fwbuild::daemon::Printer::parse(url)?;
    let token = token_file
        .map(|f| kiseki_fwbuild::daemon::read_token(&absolute(cwd, f)))
        .transpose()?;
    let mut o = kiseki_term::stdout();
    let _ = writeln!(o, "fetching the build request from {p}");
    let bytes = kiseki_fwbuild::daemon::fetch_request(&p, token.as_deref())?;
    let label = format!("from {p}");
    let z = bundle::read_bytes(&bytes).map_err(|e| format!("the request {label}: {e}"))?;
    if z.kind != bundle::Kind::Request {
        return Err(format!("{p} answered with an images zip, not a build request").into());
    }
    let built = build_request(&label, &z, cwd, "nothing was uploaded")?;
    if let Some(f) = out {
        let f = absolute(cwd, f);
        bundle::write_file(&f, &built.zip)?;
        let _ = writeln!(o, "wrote {}: a copy of the images zip", f.display());
    }
    let n = built.images;
    let _ = writeln!(
        o,
        "uploading {n} image{} ({} bytes) to {p}",
        if n == 1 { "" } else { "s" },
        built.zip.len()
    );
    let up = kiseki_fwbuild::daemon::upload_images(&p, token.as_deref(), &built.zip)?;
    for l in &up.lines {
        let _ = writeln!(o, "{l}");
    }
    if up.refused > 0 {
        return Err(format!(
            "{p}: {} of {} images refused{}",
            up.refused,
            up.total,
            if up.refused < up.total {
                " (the others are stored)"
            } else {
                ""
            }
        )
        .into());
    }
    if let Some(f) = up.failure {
        return Err(f.into());
    }
    let _ = writeln!(
        o,
        "next, on the printer: ks-fw flash --config <the daemon's config, {}> uses them (no cargo)",
        built.config
    );
    Ok(())
}

/// `import <images zip>`: every image checked and stored under
/// `$KISEKI_DATA/firmware-builds/<release>/`; one line per image; a refusal fails the
/// run (the images that checked out are stored).
fn import_zip(file: &str, origin: Option<&str>, cwd: &std::path::Path) -> Result<(), Stop> {
    let path = absolute(cwd, file);
    let z = bundle::read(&path)?;
    if z.kind == bundle::Kind::Request {
        return Err(format!(
            "{file} is a build request: build it on a machine with Rust (`ks-fw build {file} \
             --out images.zip`) and import the images zip that makes"
        )
        .into());
    }
    let images = bundle::Images::parse(&z).map_err(|e| format!("{file}: {e}"))?;
    let (repo, package) = tree()?;
    if package.is_none() {
        return Err(format!(
            "import stores images for a release package's `flash`; this ks-fw \
             runs from a checkout ({}), which keeps no saved images",
            repo.display()
        )
        .into());
    }
    let rel = saved::release(&repo)?;
    let source = source_id(&repo)?;
    let mut extra = vec![format!("imported {}", remote::utc_now())];
    if let Some(o) = origin {
        extra.push(format!("origin {o}"));
    }
    let outcomes = remote::import(
        &saved::dir(&data_dir(), &rel),
        &source,
        &rel.id,
        &images,
        &extra,
    );
    let mut o = kiseki_term::stdout();
    for r in &outcomes {
        let _ = writeln!(o, "{r}");
    }
    let refused = outcomes
        .iter()
        .filter(|r| matches!(r, remote::Outcome::Refused(..)))
        .count();
    if refused > 0 {
        return Err(format!(
            "{refused} of {} images refused{}",
            outcomes.len(),
            if refused < outcomes.len() {
                " (the others are stored)"
            } else {
                ""
            }
        )
        .into());
    }
    let _ = writeln!(
        o,
        "stored {} images in {}/: `ks-fw flash` uses them when they are its config's",
        outcomes.len(),
        saved::dir(&data_dir(), &rel).display()
    );
    Ok(())
}

/// `using saved image firmware-builds/...`, with what its key says of the build.
fn using_line(path: &std::path::Path) -> String {
    match saved::built_with(path) {
        Some(w) => format!("using saved image {} ({w})", saved::shown(path)),
        None => format!("using saved image {}", saved::shown(path)),
    }
}

/// A warning line on stderr.
fn warn(m: &str) {
    let _ = writeln!(kiseki_term::stderr(), "{}", kiseki_term::notice(m));
}

/// `flash --elf FILE` (or `debug-run`): no checkout, no cargo. Boards resolve
/// against the nearest `configs/boards` above the input (then the caller's
/// directory), the ELF's identity is checked before the flash plan is made.
fn flash_only(
    a: &args::Args,
    cwd: &std::path::Path,
    elf: &str,
) -> Result<Option<kiseki_flash::FlashPlan>, Stop> {
    let abs = |s: &str| {
        let p = PathBuf::from(s);
        if p.is_absolute() { p } else { cwd.join(p) }
    };
    let input = abs(&a.input);
    let input_dir = input.parent().map(PathBuf::from).unwrap_or_default();
    let root = plan::find_root(&[&input_dir, cwd]).unwrap_or_else(|| cwd.to_path_buf());
    let at = plan::Where {
        repo: std::fs::canonicalize(&root).unwrap_or(root),
        cwd: cwd.to_path_buf(),
        target_dir: None,
    };
    // `flash --elf` of a printer config without --device: one image, so
    // the config's one device to write (K-735).
    let mut one = a.clone();
    if let Some(names) = flash_devices(a, &at)? {
        if names.len() > 1 {
            return Err(needs_device(a, &names, &["--elf"]));
        }
        one.device = names.into_iter().next();
    }
    let a = &one;
    let p = plan::into_prebuilt(plan::plan(a, &at)?, abs(elf));
    let Some(f) = &a.flash else {
        return Err(Stop::Build("--elf needs flash or debug-run".into()));
    };
    flash_prebuilt(a, f, p, "--elf", "")
}

/// Flash the prebuilt image of `p` (`--elf`, or a saved image: `how`,
/// with `line` said first): its identity is checked against the plan
/// before the flash plan is made; `--dry-run` prints both.
fn flash_prebuilt(
    a: &args::Args,
    f: &args::FlashArgs,
    p: plan::Plan,
    how: &str,
    line: &str,
) -> Result<Option<kiseki_flash::FlashPlan>, Stop> {
    if !line.is_empty() {
        let _ = writeln!(kiseki_term::stdout(), "{line}");
    }
    if !a.print {
        let _ = writeln!(
            kiseki_term::stdout(),
            "{}",
            kiseki_term::banner("Firmware Tool")
        );
        let _ = writeln!(
            kiseki_term::stdout(),
            "image: {}",
            kiseki_term::bold(p.elf.display())
        );
    }
    // `--print` is plain whatever the stream is (scripts parse it).
    let identity =
        flash::check_elf(&p, f, a.print).map(|l| if a.print { kiseki_term::plain(&l) } else { l });
    if a.print {
        let _ = write!(kiseki_term::stdout(), "{}", p.describe_prebuilt(how));
    }
    let line = identity.map_err(Stop::Flash)?;
    let fp = flash::plan(&p, f).map_err(Stop::Flash)?;
    if a.print {
        let _ = write!(kiseki_term::stdout(), "{line}");
        let _ = write!(kiseki_term::stdout(), "{}", fp.describe());
        return Ok(None);
    }
    let _ = write!(kiseki_term::stdout(), "{line}");
    Ok(Some(fp))
}
