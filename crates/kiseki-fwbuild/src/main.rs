// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `cargo build-fw` (alias of `run -q -p kiseki-fwbuild --`): see the crate docs.

use kiseki_fwbuild::{args, flash, plan, run};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() || argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", args::USAGE);
        return if argv.is_empty() {
            ExitCode::from(2)
        } else {
            ExitCode::SUCCESS
        };
    }
    match go(&argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, e)) => {
            // A closed terminal (SIGHUP) must not turn the exit code into a
            // panic's 101: the write's error is ignored.
            let _ = writeln!(std::io::stderr(), "error: {e}");
            ExitCode::from(code)
        }
    }
}

/// Exit 1 for a build error; the flash step's own codes (1 failed after
/// touching the board, 2 refused before touching it, 3 left in a bootloader).
fn go(argv: &[String]) -> Result<(), (u8, String)> {
    build(argv)?.map_or(Ok(()), |fp| {
        let mut env = kiseki_flash::SystemEnv::new(kiseki_time::Clock::real());
        match kiseki_flash::flash(&fp, &mut env) {
            Ok(line) => {
                let _ = writeln!(std::io::stdout(), "{line}");
                Ok(())
            }
            Err(f) => Err((f.kind as u8, f.message)),
        }
    })
}

/// Parse, plan, print or build; the flash plan when `--flash` remains to run.
fn build(argv: &[String]) -> Result<Option<kiseki_flash::FlashPlan>, (u8, String)> {
    build_inner(argv).map_err(|e| match e {
        Stop::Build(m) => (1, m),
        Stop::Flash(f) => (f.kind as u8, f.message),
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
    // The checkout this tool was built from holds fw/ and configs/.
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repo = std::fs::canonicalize(&repo).map_err(|e| format!("{}: {e}", repo.display()))?;
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    let removed = plan::shaping_removed(std::env::vars());
    if !removed.is_empty() {
        eprintln!(
            "note: removed from cargo's environment (the build takes its flags from fw/.cargo/config.toml only): {}",
            removed.join(", ")
        );
    }
    let at = plan::Where {
        repo: repo.clone(),
        cwd: cwd.clone(),
        target_dir: Some(run::target_dir(&repo)?),
    };
    let p = plan::plan(&a, &at)?;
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
    run::run(&p, &repo, out.as_deref())?;
    Ok(fp)
}
