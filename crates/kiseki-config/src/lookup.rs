// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where a program finds the printer config when `--config` is not given
//! (K-775). One lookup for `ks-printer`, `ks-fw` (printer-config mode) and
//! `ks-device bench`, in this order:
//!
//! 1. `--config FILE`;
//! 2. `$KISEKI_CONFIG`;
//! 3. `$XDG_CONFIG_HOME/kiseki/printer.kdl` (`~/.config` when
//!    `XDG_CONFIG_HOME` is unset or empty, as the XDG base directory
//!    specification says).
//!
//! The flag and the variable are taken as they are (a file that is not
//! there is the loader's error, naming the file); the XDG file counts only
//! when it exists. The environment and the file system are passed in, so
//! the order is testable.

use std::path::{Path, PathBuf};

/// The variable naming a default printer config.
pub const CONFIG_VAR: &str = "KISEKI_CONFIG";

/// Where the config path came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigSource {
    /// `--config`.
    Flag,
    /// `$KISEKI_CONFIG`.
    Env,
    /// `$XDG_CONFIG_HOME/kiseki/printer.kdl`.
    Xdg,
}

/// The printer config a program uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigPath {
    /// The file (as given: relative paths stay relative).
    pub path: PathBuf,
    /// Where it came from.
    pub source: ConfigSource,
}

impl ConfigPath {
    /// The line that says which file was used when it did not come from
    /// the command line (`None` for `--config`).
    pub fn note(&self) -> Option<String> {
        let from = match self.source {
            ConfigSource::Flag => return None,
            ConfigSource::Env => format!("${CONFIG_VAR}"),
            ConfigSource::Xdg => "the XDG config directory".to_string(),
        };
        Some(format!(
            "using printer config {} (from {from})",
            self.path.display()
        ))
    }
}

/// The XDG default config file: `$XDG_CONFIG_HOME/kiseki/printer.kdl`, or
/// `$HOME/.config/kiseki/printer.kdl` when `XDG_CONFIG_HOME` is unset,
/// empty or relative; `None` when neither variable gives a base directory.
pub fn xdg_config_file(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let non_empty = |k: &str| env(k).filter(|v| !v.is_empty());
    // The specification: a relative path in XDG_CONFIG_HOME is invalid and
    // ignored.
    let base = match non_empty("XDG_CONFIG_HOME").map(PathBuf::from) {
        Some(x) if x.is_absolute() => x,
        _ => PathBuf::from(non_empty("HOME")?).join(".config"),
    };
    Some(base.join("kiseki").join("printer.kdl"))
}

/// The printer config to use: `flag` (an empty one is an error),
/// else `$KISEKI_CONFIG`, else the XDG file when it `exists`. `env` reads
/// one variable. The error names the three places.
pub fn find_config(
    flag: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<ConfigPath, String> {
    if let Some(p) = flag {
        // An explicit empty `--config ""` (an unset shell variable, say) is
        // a mistake, not "not given": it must not fall through to another
        // printer's config.
        if p.as_os_str().is_empty() {
            return Err("--config is empty: give a file, or leave the flag out".to_string());
        }
        return Ok(ConfigPath {
            path: p.to_path_buf(),
            source: ConfigSource::Flag,
        });
    }
    if let Some(v) = env(CONFIG_VAR).filter(|v| !v.is_empty()) {
        return Ok(ConfigPath {
            path: PathBuf::from(v),
            source: ConfigSource::Env,
        });
    }
    let xdg = xdg_config_file(env);
    if let Some(p) = &xdg
        && exists(p)
    {
        return Ok(ConfigPath {
            path: p.clone(),
            source: ConfigSource::Xdg,
        });
    }
    let third = match &xdg {
        Some(p) => format!("{} (not there)", p.display()),
        None => "$XDG_CONFIG_HOME/kiseki/printer.kdl (neither XDG_CONFIG_HOME nor HOME is set)"
            .to_string(),
    };
    Err(format!(
        "no printer config: give --config FILE, set ${CONFIG_VAR}, or put one at {third}"
    ))
}

/// [`find_config`] on the process environment and file system.
pub fn find_config_in_process(flag: Option<&Path>) -> Result<ConfigPath, String> {
    find_config(flag, &|k| std::env::var(k).ok(), &|p| p.is_file())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }

    fn found(
        flag: Option<&str>,
        env: &[(&str, &str)],
        files: &[&str],
    ) -> Result<ConfigPath, String> {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        find_config(flag.map(Path::new), &env_of(env), &|p| {
            files.iter().any(|f| f == p)
        })
    }

    #[test]
    fn the_flag_wins_over_everything() {
        let r = found(
            Some("a.kdl"),
            &[("KISEKI_CONFIG", "b.kdl"), ("XDG_CONFIG_HOME", "/x")],
            &["/x/kiseki/printer.kdl"],
        )
        .unwrap();
        assert_eq!(r.path, Path::new("a.kdl"));
        assert_eq!(r.source, ConfigSource::Flag);
        assert_eq!(r.note(), None);
    }

    #[test]
    fn the_variable_is_second_and_is_not_checked_for_existence() {
        let r = found(
            None,
            &[("KISEKI_CONFIG", "b.kdl"), ("XDG_CONFIG_HOME", "/x")],
            &["/x/kiseki/printer.kdl"],
        )
        .unwrap();
        assert_eq!(r.path, Path::new("b.kdl"));
        assert_eq!(r.source, ConfigSource::Env);
        let note = r.note().unwrap();
        assert!(
            note.contains("b.kdl") && note.contains("$KISEKI_CONFIG"),
            "{note}"
        );
        // empty counts as unset
        let r = found(None, &[("KISEKI_CONFIG", "")], &[]).unwrap_err();
        assert!(r.contains("no printer config"), "{r}");
    }

    #[test]
    fn xdg_config_home_then_home_dot_config() {
        let r = found(
            None,
            &[("XDG_CONFIG_HOME", "/x"), ("HOME", "/h")],
            &["/x/kiseki/printer.kdl", "/h/.config/kiseki/printer.kdl"],
        )
        .unwrap();
        assert_eq!(r.path, Path::new("/x/kiseki/printer.kdl"));
        assert_eq!(r.source, ConfigSource::Xdg);
        assert!(r.note().unwrap().contains("/x/kiseki/printer.kdl"));
        // unset or empty XDG_CONFIG_HOME: ~/.config
        for env in [
            &[("HOME", "/h")][..],
            &[("XDG_CONFIG_HOME", ""), ("HOME", "/h")][..],
        ] {
            let r = found(None, env, &["/h/.config/kiseki/printer.kdl"]).unwrap();
            assert_eq!(r.path, Path::new("/h/.config/kiseki/printer.kdl"));
        }
    }

    #[test]
    fn a_relative_xdg_config_home_is_ignored() {
        let r = found(
            None,
            &[("XDG_CONFIG_HOME", "rel"), ("HOME", "/h")],
            &["rel/kiseki/printer.kdl", "/h/.config/kiseki/printer.kdl"],
        )
        .unwrap();
        assert_eq!(r.path, Path::new("/h/.config/kiseki/printer.kdl"));
        assert_eq!(
            xdg_config_file(&|k| (k == "XDG_CONFIG_HOME").then(|| "rel".into())),
            None
        );
    }

    #[test]
    fn an_empty_flag_is_an_error_not_the_lookup() {
        let e = found(
            Some(""),
            &[("KISEKI_CONFIG", "b.kdl"), ("XDG_CONFIG_HOME", "/x")],
            &["/x/kiseki/printer.kdl"],
        )
        .unwrap_err();
        assert!(e.contains("--config is empty"), "{e}");
    }

    #[test]
    fn nothing_found_names_all_three_places() {
        let e = found(None, &[("HOME", "/h")], &[]).unwrap_err();
        for part in [
            "--config",
            "$KISEKI_CONFIG",
            "/h/.config/kiseki/printer.kdl",
        ] {
            assert!(e.contains(part), "{e}");
        }
        let e = found(None, &[], &[]).unwrap_err();
        assert!(
            e.contains("--config") && e.contains("$KISEKI_CONFIG") && e.contains("XDG_CONFIG_HOME"),
            "{e}"
        );
    }
}
