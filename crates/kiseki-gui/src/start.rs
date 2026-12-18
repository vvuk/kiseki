// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Starting `ks-gui` from its settings: the framebuffer, the backlight
//! and the touch device; then the screens, the backlight writer, the
//! touch thread with the stop's own connection, and the touch reader.
//!
//! Nothing the settings file says keeps `ks-gui`, and so its stop, from
//! starting. A device the file names that does not open is a problem
//! (logged, and listed on More, This display), and the default is used:
//! `/dev/fb0` for the framebuffer, `auto` for the backlight and the touch
//! screen. Only a framebuffer named by a flag, or the default one, that
//! does not open ends the start: there is nothing to draw on. A
//! backlight or touch device named by a flag that does not open is a
//! warning, as before: no dimming, or no touch input until it appears.
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use kiseki_time::Clock;
use kiseki_tui::stop::{Connector, StopLine};
use slint::ComponentHandle as _;

use crate::backend::Backend;
use crate::backlight::{self, Found, Sysfs, Writer};
use crate::dim::{Dimmer, LightReport};
use crate::evdev_in::{Orientation, Source};
use crate::layout;
use crate::palette;
use crate::platform::{Gui, Inbox};
use crate::rotate::Rotated;
use crate::session::Requests;
use crate::settings::{From, Settings};
use crate::touch::{self, LightOut, TouchCore, Touches};
use crate::view::View;

/// The framebuffer of `set`, opened by `open`, the device opened, and
/// the problem when the settings file's device did not open and the
/// default was used. An error when the device a flag names, or the
/// default, does not open.
pub fn framebuffer<B>(
    set: &Settings,
    mut open: impl FnMut(&Path) -> Result<B, String>,
) -> Result<(B, PathBuf, Option<String>), String> {
    let dev = &set.display.device;
    let fallback = Settings::default().display.device;
    match open(dev) {
        Ok(b) => Ok((b, dev.clone(), None)),
        Err(e) if set.source("display.device") == From::File && *dev != fallback => {
            let p = format!(
                "display device {} (from the settings file): {e}; {} is used",
                dev.display(),
                fallback.display()
            );
            match open(&fallback) {
                Ok(b) => Ok((b, fallback, Some(p))),
                Err(e2) => Err(format!("{p}, and it does not open either: {e2}")),
            }
        }
        Err(e) => Err(e),
    }
}

/// The backlight of `set` (`None`: none, or none that opens), with the
/// problem when the settings file's directory did not open and `auto`
/// was used, and the warnings to log. `root` is where backlights are
/// ([`backlight::SYSFS`]); `preview`: `auto` means none.
pub fn backlight(
    set: &Settings,
    preview: bool,
    root: &Path,
) -> (Option<Sysfs>, Option<String>, Vec<String>) {
    let mut warn = Vec::new();
    let auto = |warn: &mut Vec<String>| -> Option<Sysfs> {
        if preview {
            return None;
        }
        match Sysfs::find(root) {
            Found::None => None,
            Found::One(d) => match Sysfs::open(&d) {
                Ok(s) => Some(s),
                Err(e) => {
                    warn.push(format!("backlight: {e}; no dimming"));
                    None
                }
            },
            Found::Several(names) => {
                warn.push(format!(
                    "{} holds several backlights ({}); no dimming (--backlight DIR names one)",
                    root.display(),
                    names.join(", ")
                ));
                None
            }
        }
    };
    match set.display.backlight.as_str() {
        "none" => (None, None, warn),
        "auto" => {
            let s = auto(&mut warn);
            (s, None, warn)
        }
        d => match Sysfs::open(Path::new(d)) {
            Ok(s) => (Some(s), None, warn),
            Err(e) if set.source("display.backlight") == From::File => {
                let p = format!("backlight {d} (from the settings file): {e}; auto is used");
                let s = auto(&mut warn);
                (s, Some(p), warn)
            }
            Err(e) => {
                warn.push(format!("backlight: {e}; no dimming"));
                (None, None, warn)
            }
        },
    }
}

/// The touch device to read for `set` (`None`: none), with the problem
/// when the settings file's device did not open (`probe`) and `auto`
/// was used. With `preview`, `auto` means none (the preview feeds
/// touches itself).
pub fn touch_source(
    set: &Settings,
    preview: bool,
    mut probe: impl FnMut(&Path) -> Result<(), String>,
) -> (Option<Source>, Option<String>) {
    let auto = || (!preview).then_some(Source::Auto);
    match set.touch.device.as_str() {
        "none" => (None, None),
        "auto" => (auto(), None),
        d => {
            let p = PathBuf::from(d);
            if set.source("touch.device") != From::File {
                return (Some(Source::Path(p)), None);
            }
            match probe(&p) {
                Ok(()) => (Some(Source::Path(p)), None),
                Err(e) => (
                    auto(),
                    Some(format!(
                        "touch device {d} (from the settings file): {e}; a touch screen is looked for instead (auto)"
                    )),
                ),
            }
        }
    }
}

/// The size of the framebuffer `dev` (`/dev/fbN`) from sysfs under
/// `sys` (`/sys/class/graphics`), without opening it: `None` when it is
/// not known.
pub fn framebuffer_size(dev: &Path, sys: &Path) -> Option<(u32, u32)> {
    let name = dev.file_name()?;
    let text = std::fs::read_to_string(sys.join(name).join("virtual_size")).ok()?;
    let (w, h) = text.trim().split_once(',')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// What does not fit a display of `size` (before the rotation the
/// settings give): a display under the smallest glance, a `layout`
/// block for another display, a panel that does not fit its cell (named,
/// with the room it has and what it is short of). One line each, as
/// `--check-settings` prints them.
pub fn fit_problems(set: &Settings, size: (u32, u32)) -> Vec<String> {
    let turned = set.display.rotate.turn_size(size);
    let mut v: Vec<String> = layout::size_problem(turned).into_iter().collect();
    v.extend(
        layout::resolve(&set.choices.layouts, turned, set.choices.home_macros.len())
            .1
            .iter()
            .map(crate::settings::line),
    );
    v
}

/// What [`launch`] starts.
pub struct Launch {
    /// The clock.
    pub clock: Clock,
    /// The back end (the framebuffer opened, or the preview's).
    pub backend: Box<dyn Backend>,
    /// The settings in force (the flags applied).
    pub set: Settings,
    /// The problems so far (the file's, the devices'), one line each.
    pub problems: Vec<String>,
    /// The session's requests (`None`: a fixture, nothing is sent).
    pub requests: Option<Arc<Requests>>,
    /// The backlight opened.
    pub light: Option<Sysfs>,
    /// Whether the backlight came from the settings file (a writer that
    /// does not start is then a problem too).
    pub light_from_file: bool,
    /// The stop's connector.
    pub stop: Connector,
    /// The touch device to read.
    pub touch: Option<Source>,
    /// Drawn for the preview (it feeds touches itself).
    pub preview: bool,
}

/// What runs after [`launch`].
pub struct Running {
    /// The screens (run their loop with [`Gui::run`]).
    pub gui: Gui,
    /// The touch thread's queue.
    pub touches: Arc<Touches>,
    /// The loop's inbox.
    pub inbox: Arc<Inbox>,
    /// Set while the backlight is dimmed (the session follows more
    /// slowly).
    pub dimmed: Arc<AtomicBool>,
    /// The problems shown on This display.
    pub problems: Vec<String>,
    /// Set while the daemon's values should come at most once a second
    /// (the `lite` performance level; for the session).
    pub slow: Arc<AtomicBool>,
}

/// Start the screens, the backlight writer, the touch thread with the
/// stop's connection and the touch reader (`reader`: as
/// [`crate::evdev_in::start`]). `warn` hears what is logged. An error
/// only when a thread or the screens cannot be made.
pub fn launch(
    l: Launch,
    reader: impl FnOnce(&Clock, Source, (u32, u32), Orientation, Arc<Touches>) -> std::io::Result<()>,
    warn: impl Fn(String) + Clone + Send + 'static,
) -> Result<Running, String> {
    let Launch {
        clock,
        backend,
        set,
        mut problems,
        requests,
        light,
        light_from_file,
        stop,
        touch,
        preview,
    } = l;
    // The display's own size: the touch device maps onto it, and the
    // picture is turned on it (`rotate`), drawn at the turned size.
    let size = backend.size();
    let rot = set.display.rotate;
    let backend: Box<dyn Backend> = Box::new(Rotated::new(backend, rot));
    // A display under the smallest glance shows the stop and one line.
    if let Some(p) = layout::size_problem(rot.turn_size(size)) {
        warn(p);
    }
    // The layout's problems, on stderr (the screens list them too).
    for p in layout::resolve(
        &set.choices.layouts,
        rot.turn_size(size),
        set.choices.home_macros.len(),
    )
    .1
    {
        warn(format!("settings: {}", crate::settings::line(&p)));
    }
    let report = Arc::new(LightReport::default());
    let light: Option<Writer> = match light {
        None => None,
        Some(dev) => {
            let w2 = warn.clone();
            match backlight::start(&clock, dev, set.display.levels, report.clone(), move |m| {
                w2(format!("backlight: {m}"))
            }) {
                Ok(w) => Some(w),
                Err(e) => {
                    let m = format!("backlight: {e}; no dimming");
                    if light_from_file {
                        problems.push(format!("{m} (the settings file names it)"));
                    }
                    warn(m);
                    None
                }
            }
        }
    };
    let mut gui = Gui::new(clock.clone(), backend, set.theme)?;
    palette::apply(
        set.theme,
        set.accent,
        &gui.app().global::<crate::ui::Palette>(),
    );
    let slow = Arc::new(AtomicBool::new(false));
    gui.set_performance(set.performance, slow.clone());
    let inbox = gui.inbox();
    let touches = Touches::new(&clock);
    // The screens first: they hand the stop's place to the touch thread
    // now, before any touch can reach it.
    gui.set_shell(Box::new(View::configured(
        gui.app(),
        &clock,
        requests,
        Some(touches.clone()),
        set.choices.clone(),
        problems.clone(),
    )));
    let dimmer = light
        .as_ref()
        .map(|_| Dimmer::new(set.display.dim, clock.now()));
    let core = TouchCore::new(StopLine::new(stop, clock.now()), dimmer).with_light_report(report);
    let dimmed = core.dimmed();
    {
        let (c, t, i) = (clock.clone(), touches.clone(), inbox.clone());
        clock
            .spawn_daemon("ks-gui-touch", move || {
                touch::run(&c, core, &t, &i, light.as_ref().map(|w| w as &dyn LightOut));
            })
            .map_err(|e| format!("touch thread: {e}"))?;
    }
    match touch {
        Some(src) => reader(&clock, src, size, set.touch.orientation, touches.clone())
            .map_err(|e| format!("touch reader: {e}"))?,
        // No touch input at all: the screens say the stop cannot be
        // tapped.
        None if !preview => touches.device(false),
        None => {}
    }
    Ok(Running {
        gui,
        touches,
        inbox,
        dimmed,
        problems,
        slow,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::settings::{Flags, parse};

    fn file(src: &str) -> Settings {
        parse(Path::new("/x/gui.kdl"), src).0
    }

    #[test]
    fn the_framebuffer_size_comes_from_sysfs() {
        let sys = std::env::temp_dir().join(format!("ks-gui-fbsize-{}", std::process::id()));
        std::fs::create_dir_all(sys.join("fb1")).unwrap();
        std::fs::write(sys.join("fb1/virtual_size"), "480,272\n").unwrap();
        assert_eq!(
            framebuffer_size(Path::new("/dev/fb1"), &sys),
            Some((480, 272))
        );
        assert_eq!(framebuffer_size(Path::new("/dev/fb0"), &sys), None);
        std::fs::write(sys.join("fb1/virtual_size"), "wide").unwrap();
        assert_eq!(framebuffer_size(Path::new("/dev/fb1"), &sys), None);
        let _ = std::fs::remove_dir_all(&sys);
    }

    /// `--check-settings` names the panel that does not fit this display
    /// and by how much, after the rotation; a block that fits says
    /// nothing; a display under the smallest glance is a problem.
    #[test]
    fn fit_problems_name_the_panel_and_the_shortfall() {
        let s = file("layout \"small\" {\n home columns=4 {\n  panel \"job\"\n }\n}\n");
        let p = fit_problems(&s, (480, 272));
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(
            p[0].contains("panel \"job\"") && p[0].contains("too narrow"),
            "{p:?}"
        );
        assert!(fit_problems(&s, (800, 480)).is_empty());
        let s = file(
            "display {\n rotate 90\n}\nlayout \"272x480\" {\n home columns=1 {\n  \
             panel \"job\"\n }\n}\n",
        );
        assert!(fit_problems(&s, (480, 272)).is_empty());
        let p = fit_problems(&s, (272, 480));
        assert!(p.iter().any(|l| l.contains("another display")), "{p:?}");
        let p = fit_problems(&file(""), (128, 64));
        assert!(p[0].contains("under the smallest glance"), "{p:?}");
    }

    fn only_fb0(p: &Path) -> Result<PathBuf, String> {
        if p == Path::new("/dev/fb0") {
            Ok(p.to_path_buf())
        } else {
            Err("No such file or directory".into())
        }
    }

    /// The file's framebuffer that does not open: a problem, and
    /// /dev/fb0. A flag's, or the default, that does not open: an
    /// error (nothing to draw on).
    #[test]
    fn the_framebuffer_falls_back_only_from_the_file() {
        let s = file("display {\n device \"/dev/fb9\"\n}");
        let (_, dev, p) = framebuffer(&s, only_fb0).unwrap();
        assert_eq!(dev, Path::new("/dev/fb0"));
        let p = p.unwrap();
        assert!(p.contains("/dev/fb9 (from the settings file)"), "{p}");
        let (_, _, p) = framebuffer(&file(""), only_fb0).unwrap();
        assert_eq!(p, None);
        let flag = Settings::default().with_flags(&Flags {
            fb: Some("/dev/fb9".into()),
            ..Default::default()
        });
        assert!(framebuffer(&flag, only_fb0).is_err());
        let none = |_: &Path| -> Result<(), String> { Err("gone".into()) };
        assert!(framebuffer(&file(""), none).is_err());
        let e = framebuffer(&s, none).unwrap_err();
        assert!(e.contains("does not open either"), "{e}");
    }

    /// The file's backlight that does not open: a problem, and `auto`;
    /// a flag's: a warning only.
    #[test]
    fn the_backlight_falls_back_only_from_the_file() {
        let root = std::env::temp_dir().join(format!("ks-gui-start-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let s = file("display {\n backlight \"/sys/class/backlight/typo\"\n}");
        let (l, p, _) = backlight(&s, false, &root);
        assert!(l.is_none());
        assert!(p.unwrap().contains("auto is used"));
        let flag = Settings::default().with_flags(&Flags {
            backlight: Some("/sys/class/backlight/typo".into()),
            ..Default::default()
        });
        let (l, p, w) = backlight(&flag, false, &root);
        assert!(l.is_none() && p.is_none());
        assert_eq!(w.len(), 1, "{w:?}");
    }

    /// The file's touch device that does not open: a problem, and
    /// `auto` (none for the preview); a flag's is read as named (the
    /// reader waits for it).
    #[test]
    fn the_touch_device_falls_back_only_from_the_file() {
        let fail = |_: &Path| Err("No such file or directory".to_string());
        let s = file("touch {\n device \"/dev/input/event99\"\n}");
        let (src, p) = touch_source(&s, false, fail);
        assert!(matches!(src, Some(Source::Auto)));
        assert!(p.unwrap().contains("(from the settings file)"));
        let (src, _) = touch_source(&s, true, fail);
        assert!(src.is_none());
        let flag = Settings::default().with_flags(&Flags {
            touch: Some("/dev/input/event99".into()),
            ..Default::default()
        });
        let (src, p) = touch_source(&flag, false, fail);
        assert!(matches!(src, Some(Source::Path(_))) && p.is_none());
    }
}
