// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw` (`cargo fw`, alias of `run -q -p kiseki-fwbuild --`): see the crate docs.

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]

use kiseki_fwbuild::{args, flash, plan, printer, run, saved, source};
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
    if let Some(note) = a.resolve_config(&|k| std::env::var(k).ok(), &|p| p.is_file())? {
        warn(&note);
    }
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    if let Some(elf) = &a.elf {
        return flash_only(&a, &cwd, elf);
    }
    let (repo, package) = tree()?;
    let out = a.out.as_ref().map(|d| {
        let d = PathBuf::from(d);
        if d.is_absolute() { d } else { cwd.join(d) }
    });
    // The package's release (`builds/<YYYYMMDD>-<id>/`); a package without
    // a readable RELEASE builds as a checkout does, saving nothing.
    let release = match &package {
        Some(_) if !a.clippy && a.options_file.is_none() && (a.flash.is_some() || !a.print) => {
            match saved::release(&repo) {
                Ok(r) => Some(r),
                Err(e) => {
                    warn(&format!("{e}: built images are not saved under builds/"));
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
            warn(&format!("{e}: built images are not saved under builds/"));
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
        if !a.force_rebuild {
            match saved::lookup(&repo, rel, src, &probe) {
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
        }
        save_to = Some(saved::elf_path(&repo, rel, &probe));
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
        match saved::save(&repo, rel, src, &info, &p) {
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
        (None, Some(r)) => Ok(saved::dir(&probe.repo, r)),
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
    warn_removed();
    let at = plan::Where {
        target_dir: Some(run::target_dir(&probe.repo)?),
        ..probe
    };
    let plans = printer::plan_every(a, &at)?;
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
    // A package's saved image of exactly this build is used (not with
    // --out, whose images are always built, nor --force-rebuild).
    let reuse = match (out, release) {
        (None, Some(r)) if !a.force_rebuild => Some(r),
        _ => None,
    };
    let saved_image = |p: &plan::Plan| match reuse.map(|r| saved::lookup(&at.repo, r, &source, p)) {
        Some(saved::Found::Hit(path)) => Ok(path),
        Some(saved::Found::Stale(path, why)) => Err(Some((path, why))),
        _ => Err(None),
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

/// `using saved image builds/...`, with what its key says of the build.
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
