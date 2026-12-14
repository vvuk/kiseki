// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ks-fw` (`cargo fw`, alias of `run -q -p kiseki-fwbuild --`): see the crate docs.

// Output goes through kiseki-term or `write!` to a stream, never `print!`:
// the macros panic on a closed pipe or a hangup (docs/development.md,
// "CLI messages").
#![warn(clippy::print_stdout, clippy::print_stderr)]

use kiseki_fwbuild::{args, flash, plan, printer, run, saved};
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

fn build_inner(argv: &[String]) -> Result<Option<kiseki_flash::FlashPlan>, Stop> {
    let a = args::parse(argv)?;
    plan::check_env(std::env::vars())?;
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    if let Some(elf) = &a.elf {
        return flash_only(&a, &cwd, elf);
    }
    // fw/ and configs/: beside the binary in a release package, else the
    // checkout this tool was built from.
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
        )
        .into());
    }
    let repo = std::fs::canonicalize(&repo).map_err(|e| format!("{}: {e}", repo.display()))?;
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
    // A package's saved image of exactly this build: flashed as `--elf`
    // would flash it, no cargo (nothing of the key depends on the target
    // directory, so the plan is made without asking cargo for it).
    let mut save_to = None;
    if let (Some(f), Some(rel)) = (&a.flash, &release) {
        let probe = plan::plan(
            &a,
            &plan::Where {
                repo: repo.clone(),
                cwd: cwd.clone(),
                target_dir: None,
            },
        )?;
        if !a.force_rebuild {
            match saved::lookup(&repo, rel, &probe) {
                saved::Found::Hit(path) => {
                    let line = format!("using saved image {}", saved::shown(&path));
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
    if let Some(rel) = &release {
        match saved::save(&repo, rel, &p) {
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
    let dest = match (building, out, release) {
        (false, ..) => None,
        (true, Some(d), _) => Some(d.to_path_buf()),
        (true, None, Some(r)) => Some(saved::dir(&probe.repo, r)),
        (true, None, None) => {
            // Load and plan the config first (no cargo needed), so a bad
            // path or a config with nothing to build is reported as that.
            printer::plan_every(a, &probe)?;
            return Err(format!(
                "`build` without --device builds every device of {} and needs a directory for \
                 the images: give --out DIR (or --device NAME to build one device as before)",
                a.input
            )
            .into());
        }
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
        if let Some(dir) = &dest {
            for f in saved::save_in(dir, release, p).map_err(failed)? {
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
