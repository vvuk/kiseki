// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `cargo build-fw` (alias of `run -q -p kiseki-fwbuild --`): see the crate docs.

use kiseki_fwbuild::{args, flash, plan, run};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

/// The program's banner line, printed before a flash run.
fn banner() -> String {
    format!(
        "Kiseki Firmware Tool {}",
        env!("CARGO_PKG_VERSION")
            .rsplit_once('.')
            .map_or(env!("CARGO_PKG_VERSION"), |(major_minor, _)| major_minor)
    )
}

/// Print a failure: its first line red, the rest as it is, then what was
/// left alone (once, from the failure, instead of in every message), then
/// `Failed.` ([`kiseki_style`]; the styles are stderr's).
fn report(message: &str, nothing: Option<&str>) {
    let s = kiseki_style::Styles::for_stderr();
    let mut lines = message.lines();
    let _ = writeln!(
        std::io::stderr(),
        "{}",
        s.error(lines.next().unwrap_or_default())
    );
    for l in lines {
        let _ = writeln!(std::io::stderr(), "{l}");
    }
    if let Some(line) = nothing {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
    let _ = writeln!(std::io::stderr(), "\n{}", s.error("Failed."));
}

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
fn go(argv: &[String]) -> Result<(), (u8, String, Option<&'static str>)> {
    build(argv)?.map_or(Ok(()), |fp| {
        let mut env = kiseki_flash::SystemEnv::new(kiseki_time::Clock::real());
        match kiseki_flash::flash(&fp, &mut env) {
            Ok(line) => {
                let _ = writeln!(std::io::stdout(), "{line}");
                Ok(())
            }
            Err(f) => Err((f.kind as u8, f.message, f.nothing)),
        }
    })
}

/// Parse, plan, print or build; the flash plan when `--flash` remains to run.
fn build(
    argv: &[String],
) -> Result<Option<kiseki_flash::FlashPlan>, (u8, String, Option<&'static str>)> {
    build_inner(argv).map_err(|e| match e {
        Stop::Build(m) => (1, m, None),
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
    let repo = plan::tree_root(exe.as_deref(), &built_from);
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
    let removed = plan::shaping_removed(std::env::vars());
    if !removed.is_empty() {
        let s = kiseki_style::Styles::for_stderr();
        eprintln!(
            "{}",
            s.warn(&format!(
                "removed from cargo's environment (the build takes its flags from fw/.cargo/config.toml only): {}",
                removed.join(", ")
            ))
        );
    }
    let at = plan::Where {
        repo: repo.clone(),
        cwd: cwd.clone(),
        target_dir: Some(run::target_dir(&repo)?),
    };
    let p = plan::plan(&a, &at)?;
    if let Some(f) = &a.options_file {
        let path = cwd.join(f);
        run::write_options_to(&p, &path)?;
        print!("{}", p.describe_options_file(&path));
        return Ok(None);
    }
    let fp = match &a.flash {
        Some(f) => Some(flash::plan(&p, f).map_err(Stop::Flash)?),
        None => None,
    };
    if a.print {
        print!("{}", p.describe());
        if let Some(fp) = &fp {
            print!("{}", fp.describe());
        }
        return Ok(None);
    }
    let out = a.out.as_ref().map(|d| {
        let d = PathBuf::from(d);
        if d.is_absolute() { d } else { cwd.join(d) }
    });
    if fp.is_some() {
        let s = kiseki_style::Styles::for_stdout();
        let _ = writeln!(std::io::stdout(), "{}", banner());
        let _ = writeln!(
            std::io::stdout(),
            "image: {}",
            s.bold(&p.elf.display().to_string())
        );
        let _ = writeln!(
            std::io::stdout(),
            "build hash: {}",
            s.bold(&format!("{:#018x}", p.build_hash))
        );
    }
    run::run(&p, &repo, out.as_deref())?;
    Ok(fp)
}

/// `--flash --elf FILE`: no checkout, no cargo. Boards resolve against the
/// nearest `configs/boards` above the input (then the caller's directory),
/// the ELF's identity is checked before the flash plan is made.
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
        return Err(Stop::Build("--elf needs --flash".into()));
    };
    let s = kiseki_style::Styles::for_stdout();
    if !a.print {
        let _ = writeln!(std::io::stdout(), "{}", banner());
        let _ = writeln!(
            std::io::stdout(),
            "image: {}",
            s.bold(&p.elf.display().to_string())
        );
    }
    let identity = flash::check_elf(
        &p,
        f,
        if a.print {
            kiseki_style::Styles::plain()
        } else {
            s
        },
        a.print,
    );
    if a.print {
        print!("{}", p.describe_prebuilt());
    }
    let line = identity.map_err(Stop::Flash)?;
    let fp = flash::plan(&p, f).map_err(Stop::Flash)?;
    if a.print {
        print!("{line}");
        print!("{}", fp.describe());
        return Ok(None);
    }
    print!("{line}");
    Ok(Some(fp))
}
