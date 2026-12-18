// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The backlight through `/sys/class/backlight/NAME/`: `max_brightness`
//! is read once, `brightness` is written. Opening it writes the current
//! brightness back, so a backlight this user cannot write (often only
//! root can) is found at the start and left alone: no dimming. The
//! writes run on a thread of their own, so the touch thread never waits
//! for one (a backlight behind a slow bus can take milliseconds); only
//! the latest level is kept while one is being written. The writer
//! reports back ([`LightReport`]): the screen counts as dark only after
//! a write of off worked, and the first failed write ends the dimming
//! for good (the screen is then taken as always lit, so no touch is
//! ever taken as a wake-up touch on a lit screen).
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiseki_time::{Clock, Monitor};

use crate::dim::{Light, LightReport};
use crate::touch::LightOut;

/// Where the backlights are.
pub const SYSFS: &str = "/sys/class/backlight";

/// A backlight in sysfs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sysfs {
    dir: PathBuf,
    max: u32,
}

/// The brightness levels, in percent of the maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Levels {
    /// Full.
    pub full: u8,
    /// Dimmed.
    pub dim: u8,
}

impl Default for Levels {
    /// Full brightness, dimmed to 20 % (the proposal's example settings).
    fn default() -> Self {
        Levels { full: 100, dim: 20 }
    }
}

impl Levels {
    /// The value to write for `l` on a backlight whose maximum is `max`.
    /// Dimmed is never 0 (a dimmed screen stays readable) unless the
    /// maximum is.
    pub fn value(&self, l: Light, max: u32) -> u32 {
        let pct = |p: u8| (u64::from(max) * u64::from(p.min(100)) / 100) as u32;
        match l {
            Light::Full => pct(self.full).max(1).min(max),
            Light::Dim => pct(self.dim).max(1).min(max),
            Light::Off => 0,
        }
    }
}

/// What `--backlight auto` finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// No backlight: no dimming.
    None,
    /// The only one.
    One(PathBuf),
    /// Several, by name: no dimming (which one lights this display is
    /// not known); `--backlight DIR` names one.
    Several(Vec<String>),
}

impl Sysfs {
    /// The backlight in `dir` (`/sys/class/backlight/NAME`). Its current
    /// brightness is written back to it: a backlight that cannot be
    /// written is an error here, not a dimmer that believes the screen
    /// is off when it is not.
    pub fn open(dir: &Path) -> Result<Sysfs, String> {
        let f = dir.join("max_brightness");
        let s = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        let max = s
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|m| *m > 0)
            .ok_or_else(|| format!("{}: not a maximum: {:?}", f.display(), s.trim()))?;
        let b = dir.join("brightness");
        let now = std::fs::read_to_string(&b).map_err(|e| format!("{}: {e}", b.display()))?;
        let dev = Sysfs {
            dir: dir.to_path_buf(),
            max,
        };
        let now = now.trim().parse::<u32>().unwrap_or(max);
        dev.write(now)
            .map_err(|e| format!("{}: cannot be written: {e}", b.display()))?;
        Ok(dev)
    }

    /// The backlights under `root` (`/sys/class/backlight`).
    pub fn find(root: &Path) -> Found {
        let Ok(rd) = std::fs::read_dir(root) else {
            return Found::None;
        };
        let mut all: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        all.sort();
        match all.len() {
            0 => Found::None,
            1 => all.pop().map_or(Found::None, Found::One),
            _ => Found::Several(
                all.iter()
                    .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
                    .collect(),
            ),
        }
    }

    /// The maximum brightness.
    pub fn max(&self) -> u32 {
        self.max
    }

    /// Write a brightness.
    pub fn write(&self, v: u32) -> std::io::Result<()> {
        std::fs::write(
            self.dir.join("brightness"),
            format!("{}\n", v.min(self.max)),
        )
    }
}

#[derive(Debug, Default)]
struct Slot {
    want: Option<Light>,
    quit: bool,
}

/// The writer thread's handle: [`LightOut`] for the touch thread.
#[derive(Debug, Clone)]
pub struct Writer(Arc<Monitor<Slot>>);

impl LightOut for Writer {
    fn set(&self, l: Light) {
        self.0.lock().want = Some(l);
        self.0.notify_all();
    }
}

impl Writer {
    /// End the thread.
    pub fn quit(&self) {
        self.0.lock().quit = true;
        self.0.notify_all();
    }
}

/// Start the writer thread for `dev` at `levels`; it writes the full
/// level first. Each write that works is told to `back` (dark or not);
/// the first that fails is reported to `report`, marks `back` failed,
/// and ends the writing (the dimming stops; the screen stays as it is).
pub fn start(
    clock: &Clock,
    dev: Sysfs,
    levels: Levels,
    back: Arc<LightReport>,
    report: impl Fn(String) + Send + 'static,
) -> std::io::Result<Writer> {
    let slot = Arc::new(Monitor::new(
        clock,
        Slot {
            want: Some(Light::Full),
            quit: false,
        },
    ));
    let s = slot.clone();
    clock.spawn_daemon("ks-gui-backlight", move || {
        loop {
            let Some(l) = s.wait_until(None, |q| {
                if q.quit {
                    return Some(None);
                }
                q.want.take().map(Some)
            }) else {
                return;
            };
            let Some(l) = l else { return };
            // Not dark from before the write: a touch while it is made
            // acts.
            back.set_off(false);
            match dev.write(levels.value(l, dev.max())) {
                Ok(()) => back.set_off(l == Light::Off),
                Err(e) => {
                    back.set_failed();
                    report(format!(
                        "{}: {e}; no dimming from now on",
                        dev.dir.join("brightness").display()
                    ));
                    return;
                }
            }
        }
    })?;
    Ok(Writer(slot))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ks-gui-bl-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn levels() {
        let l = Levels::default();
        assert_eq!(l.value(Light::Full, 255), 255);
        assert_eq!(l.value(Light::Dim, 255), 51);
        assert_eq!(l.value(Light::Off, 255), 0);
        assert_eq!(l.value(Light::Dim, 1), 1, "dimmed is never off");
        let l = Levels { full: 200, dim: 0 };
        assert_eq!(l.value(Light::Full, 7), 7);
        assert_eq!(l.value(Light::Dim, 7), 1);
    }

    #[test]
    fn opens_and_writes() {
        let d = dir("open");
        std::fs::write(d.join("max_brightness"), "255\n").unwrap();
        std::fs::write(d.join("brightness"), "100\n").unwrap();
        let s = Sysfs::open(&d).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("brightness")).unwrap(),
            "100\n",
            "the current brightness written back"
        );
        assert_eq!(s.max(), 255);
        s.write(51).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("brightness")).unwrap(),
            "51\n"
        );
        s.write(999).unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("brightness")).unwrap(),
            "255\n"
        );
        std::fs::write(d.join("max_brightness"), "0\n").unwrap();
        assert!(Sysfs::open(&d).is_err());
        std::fs::write(d.join("max_brightness"), "x\n").unwrap();
        assert!(Sysfs::open(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn finds_the_only_one() {
        let d = dir("find");
        assert_eq!(Sysfs::find(&d), Found::None);
        assert_eq!(Sysfs::find(&d.join("missing")), Found::None);
        std::fs::create_dir_all(d.join("rpi_backlight")).unwrap();
        assert_eq!(Sysfs::find(&d), Found::One(d.join("rpi_backlight")));
        std::fs::create_dir_all(d.join("other")).unwrap();
        assert_eq!(
            Sysfs::find(&d),
            Found::Several(vec!["other".into(), "rpi_backlight".into()])
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The writer thread writes the full level first, then the latest
    /// level asked for (virtual time).
    #[test]
    fn the_writer_writes_the_latest_level() {
        let clock = kiseki_time::World::new(1);
        let d = dir("writer");
        std::fs::write(d.join("max_brightness"), "100\n").unwrap();
        std::fs::write(d.join("brightness"), "100\n").unwrap();
        let back = Arc::new(LightReport::default());
        let w = start(
            &clock,
            Sysfs::open(&d).unwrap(),
            Levels::default(),
            back.clone(),
            |_| {},
        )
        .unwrap();
        clock.sleep(std::time::Duration::from_millis(10));
        assert_eq!(
            std::fs::read_to_string(d.join("brightness")).unwrap(),
            "100\n"
        );
        w.set(Light::Dim);
        clock.sleep(std::time::Duration::from_millis(10));
        assert_eq!(
            std::fs::read_to_string(d.join("brightness")).unwrap(),
            "20\n"
        );
        assert!(!back.is_off());
        w.set(Light::Off);
        clock.sleep(std::time::Duration::from_millis(10));
        assert_eq!(
            std::fs::read_to_string(d.join("brightness")).unwrap(),
            "0\n"
        );
        assert!(back.is_off(), "dark once the write of off worked");
        assert!(!back.failed());
        w.quit();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A backlight that cannot be written: refused at open (the reviewer's
    /// case: `brightness` writable by root only), and a write that fails
    /// later marks the report failed and never dark.
    #[test]
    fn an_unwritable_backlight() {
        let d = dir("ro");
        std::fs::write(d.join("max_brightness"), "100\n").unwrap();
        // A directory where the file should be: every write fails, as
        // for a user without the right (tests may run as root, so file
        // modes would not do).
        std::fs::create_dir_all(d.join("brightness")).unwrap();
        let e = Sysfs::open(&d).unwrap_err();
        assert!(e.contains("brightness"), "{e}");

        // Writable at open, then not.
        let d = dir("ro-later");
        std::fs::write(d.join("max_brightness"), "100\n").unwrap();
        std::fs::write(d.join("brightness"), "100\n").unwrap();
        let dev = Sysfs::open(&d).unwrap();
        std::fs::remove_file(d.join("brightness")).unwrap();
        std::fs::create_dir_all(d.join("brightness")).unwrap();
        let clock = kiseki_time::World::new(1);
        let back = Arc::new(LightReport::default());
        let said = Arc::new(std::sync::Mutex::new(Vec::new()));
        let s2 = said.clone();
        let w = start(&clock, dev, Levels::default(), back.clone(), move |m| {
            s2.lock().unwrap().push(m)
        })
        .unwrap();
        clock.sleep(std::time::Duration::from_millis(10));
        w.set(Light::Off);
        clock.sleep(std::time::Duration::from_millis(10));
        assert!(back.failed());
        assert!(!back.is_off(), "never taken as dark");
        assert_eq!(said.lock().unwrap().len(), 1, "said once");
        let _ = std::fs::remove_dir_all(&d);
    }
}
