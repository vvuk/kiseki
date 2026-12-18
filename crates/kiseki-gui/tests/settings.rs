// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The settings file `gui.kdl`: every key, every refusal and its
//! fallback, the bounded read, the flags over the file, and a
//! deterministic fuzz of `parse` (no panic, the limits always hold).
#![allow(clippy::unwrap_used, clippy::panic, clippy::float_cmp)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use kiseki_gui::defaults::{Choices, HomeMacro, Preset, Screen};
use kiseki_gui::palette::{Accent, Theme};
use kiseki_gui::settings::{self as st, From, Settings};
use slint::ComponentHandle as _;
use slint::Model as _;

fn p(src: &str) -> (Settings, Vec<String>) {
    let (s, d) = st::parse(Path::new("/x/gui.kdl"), src);
    (s, d.iter().map(st::line).collect())
}

/// Parses `src`; exactly one problem, which contains `want`.
fn one(src: &str, want: &str) -> Settings {
    let (s, d) = p(src);
    assert_eq!(d.len(), 1, "{src:?}: {d:#?}");
    assert!(d[0].contains(want), "{src:?}: {:?} lacks {want:?}", d[0]);
    s
}

fn example() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user/examples/gui.kdl"),
    )
    .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ks-gui-settings-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ------------------------------------------------------------- good values

#[test]
fn settings_every_key_with_good_values() {
    let (s, d) = p(r#"
        format-version 1
        display {
            device "/dev/fb1"
            channel-order "bgr"
            backlight "/sys/class/backlight/rpi_backlight"
            brightness 80
            dim after-s=60 to=30
            off after-s=600 while-printing=#true
            rotate 180
        }
        touch {
            device "/dev/input/event3"
            swap-xy #true
            invert-x #true
            invert-y #false
            drag-px 14
        }
        theme "paper" accent="teal"
        screens "home" "heat" "move" "more"
        home {
            macro "load_filament" label="Load"
            macro "PARK" ask=#true
        }
        preheat "PLA" hotend=210 bed=55.5
        preheat "TPU" hotend=230 bed=0
        jog-steps 0.05 0.5 5 100
        extrude-steps 2 20 50
        tune-steps z=0.005 speed=10 flow=2 fan=5
        bed-heater "plate"
        confirm cancel=#false delete=#false all-off=#false print=#false reconnect=#false reload=#false macros=#true
        performance "lite"
        layout "480x272" {
            rail "bottom"
            home columns=2 {
                panel "heaters" tall=#true
                panel "live-tune"
            }
            heat columns=1 {
                panel "heaters"
            }
        }
    "#);
    assert!(d.is_empty(), "{d:#?}");
    assert_eq!(s.display.rotate, kiseki_gui::rotate::Rotation::R180);
    assert_eq!(
        s.touch.orientation.rotate,
        kiseki_gui::rotate::Rotation::R180
    );
    assert_eq!(s.performance, kiseki_gui::perf::Level::Lite);
    {
        use kiseki_gui::layout::{Name, Panel, Rail};
        let b = &s.choices.layouts[0];
        assert_eq!((b.name, b.rail), (Name::Size(480, 272), Rail::Bottom));
        let h = b.home.as_ref().unwrap();
        assert_eq!(h.columns, 2);
        assert_eq!(
            h.panels
                .iter()
                .map(|n| (n.panel, n.tall))
                .collect::<Vec<_>>(),
            vec![(Panel::Heaters, true), (Panel::LiveTune, false)]
        );
        assert_eq!(b.heat.as_ref().unwrap().panels[0].panel, Panel::HeatList);
    }
    assert_eq!(s.display.device, PathBuf::from("/dev/fb1"));
    assert_eq!(
        s.display.channel_order,
        kiseki_gui::frame::ChannelOrder::Bgr
    );
    assert_eq!(s.display.backlight, "/sys/class/backlight/rpi_backlight");
    assert_eq!((s.display.levels.full, s.display.levels.dim), (80, 30));
    assert_eq!(s.display.dim.dim_after, Some(Duration::from_secs(60)));
    assert_eq!(s.display.dim.off_after, Some(Duration::from_secs(600)));
    assert!(s.display.dim.off_while_busy);
    assert_eq!(s.touch.device, "/dev/input/event3");
    let o = s.touch.orientation;
    assert!(o.swap_xy && o.invert_x && !o.invert_y);
    assert_eq!((s.theme, s.accent), (Theme::Paper, Accent::Teal));
    let c = &s.choices;
    assert_eq!(
        c.screens,
        vec![Screen::Home, Screen::Heat, Screen::Move, Screen::More]
    );
    assert_eq!(
        c.home_macros,
        vec![
            HomeMacro {
                name: "LOAD_FILAMENT".into(),
                label: "Load".into(),
                ask: false,
            },
            HomeMacro {
                name: "PARK".into(),
                label: "PARK".into(),
                ask: true,
            },
        ]
    );
    assert_eq!(
        c.presets,
        vec![
            Preset {
                name: "PLA".into(),
                hotend: 210.0,
                bed: 55.5
            },
            Preset {
                name: "TPU".into(),
                hotend: 230.0,
                bed: 0.0
            },
        ]
    );
    assert_eq!(c.jog_steps, vec![0.05, 0.5, 5.0, 100.0]);
    assert_eq!(c.e_steps, vec![2.0, 20.0, 50.0]);
    assert_eq!(
        (c.z_step, c.speed_step, c.flow_step, c.fan_step),
        (0.005, 10.0, 2.0, 5.0)
    );
    assert_eq!(c.bed.as_deref(), Some("plate"));
    let k = c.confirm;
    assert!(!k.cancel && !k.delete && !k.all_off && !k.print && !k.reconnect && !k.reload);
    assert!(k.macros);
    assert_eq!(c.drag_px, 14.0);
    // The screens left out are gone from the screens too: the rail, and
    // the small layout's More (Files and Calibrate).
    let clock = kiseki_time::World::new(1);
    let mut g = kiseki_gui::platform::Gui::new(
        clock.clone(),
        Box::new(kiseki_gui::backend::Memory::new(
            320,
            240,
            kiseki_gui::frame::PixelFormat::Xrgb8888,
        )),
        Theme::Graphite,
    )
    .unwrap();
    g.set_shell(Box::new(kiseki_gui::view::View::configured(
        g.app(),
        &clock,
        None,
        None,
        c.clone(),
        Vec::new(),
    )));
    let pr = g.app().global::<kiseki_gui::ui::Printer>();
    assert!(!pr.get_more_files(), "Files left out");
    assert!(!pr.get_more_calibrate(), "Calibrate left out");
    let rail: Vec<i32> = pr.get_rail().iter().collect();
    assert_eq!(rail, vec![0, 3, 2, 5]);
    // Every row came from the file, but Recover's, which is no setting.
    for (key, _, from) in s.table() {
        let want = if key == "confirm.recover" {
            From::Default
        } else {
            From::File
        };
        assert_eq!(from, want, "{key}");
    }
}

#[test]
fn settings_dim_and_off_can_be_turned_off() {
    let (s, d) = p("display {\n dim #false\n off #false\n}\n");
    assert!(d.is_empty(), "{d:?}");
    assert_eq!(s.display.dim.dim_after, None);
    assert_eq!(s.display.dim.off_after, None);
    let t = s.table();
    assert!(t.contains(&("display.dim", "never".into(), From::File)));
    assert!(t.contains(&("display.off", "never".into(), From::File)));
}

#[test]
fn settings_screens_always_hold_home_and_more() {
    let s = one(
        r#"screens "files" "more""#,
        "\"home\" is always on the rail",
    );
    assert_eq!(
        s.choices.screens,
        vec![Screen::Home, Screen::Files, Screen::More]
    );
    let s = one(r#"screens "home" "heat""#, "\"more\" is always on the rail");
    assert_eq!(
        s.choices.screens,
        vec![Screen::Home, Screen::Heat, Screen::More]
    );
    let s = one(
        r#"screens "home" "hat" "more""#,
        "unknown screen \"hat\"; left out (did you mean `heat`?",
    );
    assert_eq!(s.choices.screens, vec![Screen::Home, Screen::More]);
    let s = one(r#"screens "home" "move" "move" "more""#, "named twice");
    assert_eq!(
        s.choices.screens,
        vec![Screen::Home, Screen::Move, Screen::More]
    );
    // The user's order stands while both are there.
    let (s, d) = p(r#"screens "more" "home""#);
    assert!(d.is_empty());
    assert_eq!(s.choices.screens, vec![Screen::More, Screen::Home]);
}

#[test]
fn settings_example_file_is_the_defaults_with_no_problem() {
    let (s, d) = p(&example());
    assert!(d.is_empty(), "{d:#?}");
    let def = Settings::default();
    assert_eq!(s.choices, Choices::default());
    assert_eq!(s.display, def.display);
    assert_eq!(s.touch, def.touch);
    assert_eq!((s.theme, s.accent), (def.theme, def.accent));
}

// ------------------------------------------------------- bad values

/// A file, the problem it has, and what must hold after it.
type Case<'a> = (&'a str, &'a str, &'a dyn Fn(&Settings) -> bool);

/// Each bad value: one problem, and the default holds.
#[test]
fn settings_bad_values_take_their_default() {
    let cases: &[Case] = &[
        ("format-version 2", "format-version 2 is not known", &|s| {
            *s == Settings::default()
        }),
        ("format-version \"1\"", "expected an integer", &|s| {
            *s == Settings::default()
        }),
        ("display {\n brightness 0\n}", "outside 10..=100", &|s| {
            s.display.levels.full == 100
        }),
        ("display {\n brightness 9\n}", "outside 10..=100", &|s| {
            s.display.levels.full == 100
        }),
        ("display {\n brightness 101\n}", "outside 10..=100", &|s| {
            s.display.levels.full == 100
        }),
        (
            "display {\n brightness 50.5\n}",
            "expected an integer",
            &|s| s.display.levels.full == 100,
        ),
        ("display {\n device \"\"\n}", "non-empty", &|s| {
            s.display.device == Path::new("/dev/fb0")
        }),
        ("display {\n backlight 3\n}", "expected a string", &|s| {
            s.display.backlight == "auto"
        }),
        ("display {\n dim after-s=9\n}", "outside 10..=86400", &|s| {
            s.display.dim.dim_after == Some(Duration::from_secs(120))
        }),
        (
            "display {\n dim after-s=86401\n}",
            "outside 10..=86400",
            &|s| s.display.dim.dim_after == Some(Duration::from_secs(120)),
        ),
        ("display {\n dim after-s=#nan\n}", "finite", &|s| {
            s.display.dim.dim_after == Some(Duration::from_secs(120))
        }),
        ("display {\n dim to=0\n}", "outside 5..=100", &|s| {
            s.display.levels.dim == 20
        }),
        ("display {\n dim to=4\n}", "outside 5..=100", &|s| {
            s.display.levels.dim == 20
        }),
        (
            "display {\n brightness 40\n dim to=60\n}",
            "above the brightness 40",
            &|s| s.display.levels.dim == 40 && s.display.levels.full == 40,
        ),
        (
            "display {\n dim to=60\n brightness 40\n}",
            "above the brightness 40",
            &|s| s.display.levels.dim == 40,
        ),
        ("display {\n dim \"no\"\n}", "#true or #false", &|s| {
            s.display.dim.dim_after.is_some()
        }),
        (
            "display {\n off after-s=59 while-printing=#true\n}",
            "outside 60..=86400",
            &|s| {
                s.display.dim.off_after == Some(Duration::from_secs(1800))
                    && s.display.dim.off_while_busy
            },
        ),
        (
            "display {\n off while-printing=1\n}",
            "#true or #false",
            &|s| !s.display.dim.off_while_busy,
        ),
        ("touch {\n swap-xy \"yes\"\n}", "#true or #false", &|s| {
            !s.touch.orientation.swap_xy
        }),
        ("touch {\n drag-px 3\n}", "outside 4..=40", &|s| {
            s.choices.drag_px == 10.0
        }),
        ("touch {\n drag-px 41\n}", "outside 4..=40", &|s| {
            s.choices.drag_px == 10.0
        }),
        ("touch {\n drag-px \"12\"\n}", "expected a number", &|s| {
            s.choices.drag_px == 10.0
        }),
        ("confirm macros=1", "#true or #false", &|s| {
            !s.choices.confirm.macros
        }),
        (
            "home {\n macro \"PURGE\" ask=\"yes\"\n}",
            "#true or #false",
            &|s| s.choices.home_macros.len() == 1 && !s.choices.home_macros[0].ask,
        ),
        ("touch {\n device \"\"\n}", "non-empty", &|s| {
            s.touch.device == "auto"
        }),
        ("theme \"dark\"", "unknown value \"dark\"", &|s| {
            s.theme == Theme::Graphite
        }),
        (
            "theme \"paper\" accent=\"red\"",
            "unknown value \"red\"",
            &|s| s.theme == Theme::Paper && s.accent == Accent::Blue,
        ),
        ("theme \"papr\"", "did you mean `paper`?", &|s| {
            s.theme == Theme::Graphite
        }),
        ("screens", "needs a screen as argument 1", &|s| {
            s.choices.screens == Choices::default().screens
        }),
        (
            "home {\n macro \"LOAD-FILAMENT\"\n}",
            "not a macro name",
            &|s| s.choices.home_macros.is_empty(),
        ),
        ("home {\n macro \"\"\n}", "not a macro name", &|s| {
            s.choices.home_macros.is_empty()
        }),
        (
            "home {\n macro \"PARK\" label=\"abcdefghijklmnopqrstuvwxy\"\n}",
            "longer than 24",
            &|s| s.choices.home_macros[0].label == "PARK",
        ),
        (
            "preheat \"PLA\" hotend=10000 bed=60",
            "outside 0..=9999",
            &|s| s.choices.presets == Choices::default().presets,
        ),
        (
            "preheat \"PLA\" hotend=-1 bed=60",
            "outside 0..=9999",
            &|s| s.choices.presets == Choices::default().presets,
        ),
        ("preheat \"PLA\" hotend=#inf bed=60", "finite", &|s| {
            s.choices.presets == Choices::default().presets
        }),
        (
            "preheat \"PLA\" hotend=200",
            "needs the property `bed=`",
            &|s| s.choices.presets == Choices::default().presets,
        ),
        (
            "preheat \"ABCDEFGHIJKLM\" hotend=200 bed=60",
            "at most 12 characters",
            &|s| s.choices.presets == Choices::default().presets,
        ),
        ("preheat \"\" hotend=200 bed=60", "non-empty", &|s| {
            s.choices.presets == Choices::default().presets
        }),
        ("jog-steps 0.1 1 10", "exactly 4 steps, found 3", &|s| {
            s.choices.jog_steps == Choices::default().jog_steps
        }),
        (
            "jog-steps 0.1 1 10 50 60",
            "exactly 4 steps, found 5",
            &|s| s.choices.jog_steps == Choices::default().jog_steps,
        ),
        ("jog-steps 0 1 10 50", "above 0", &|s| {
            s.choices.jog_steps == Choices::default().jog_steps
        }),
        ("jog-steps 0.1 1 10 100.5", "at most 100", &|s| {
            s.choices.jog_steps == Choices::default().jog_steps
        }),
        (
            "jog-steps 0.1 10 1 50",
            "larger than the one before",
            &|s| s.choices.jog_steps == Choices::default().jog_steps,
        ),
        ("jog-steps 1 1 10 50", "larger than the one before", &|s| {
            s.choices.jog_steps == Choices::default().jog_steps
        }),
        ("extrude-steps 1 5", "exactly 3 steps", &|s| {
            s.choices.e_steps == Choices::default().e_steps
        }),
        ("extrude-steps 5 1 10", "larger than the one before", &|s| {
            s.choices.e_steps == Choices::default().e_steps
        }),
        ("extrude-steps 1 5 -10", "above 0", &|s| {
            s.choices.e_steps == Choices::default().e_steps
        }),
        ("tune-steps z=0.0001", "outside 0.001..=1", &|s| {
            s.choices.z_step == 0.01
        }),
        ("tune-steps z=2", "outside 0.001..=1", &|s| {
            s.choices.z_step == 0.01
        }),
        ("tune-steps speed=0", "outside 1..=100", &|s| {
            s.choices.speed_step == 5.0
        }),
        ("tune-steps flow=101", "outside 1..=100", &|s| {
            s.choices.flow_step == 1.0
        }),
        ("tune-steps fan=0.5", "outside 1..=100", &|s| {
            s.choices.fan_step == 10.0
        }),
        ("bed-heater \"heaters.bed\"", "invalid name", &|s| {
            s.choices.bed.is_none()
        }),
        ("confirm cancel=1", "#true or #false", &|s| {
            s.choices.confirm.cancel
        }),
        (
            "theme \"paper\"\ntheme \"graphite\"",
            "duplicate `theme`",
            &|s| s.theme == Theme::Paper,
        ),
        (
            "display {\n brightness 50\n brightness 60\n}",
            "duplicate `brightness`",
            &|s| s.display.levels.full == 50,
        ),
        ("(t)theme \"paper\"", "type annotations", &|s| {
            s.theme == Theme::Paper
        }),
    ];
    for (src, want, ok) in cases {
        let s = one(src, want);
        assert!(ok(&s), "{src:?}: the default did not hold: {s:#?}");
    }
}

#[test]
fn settings_extra_presets_and_macros_are_left_out() {
    let src = (1..=6)
        .map(|i| format!("preheat \"P{i}\" hotend={} bed=50\n", 200 + i))
        .collect::<String>();
    let (s, d) = p(&src);
    assert_eq!(d.len(), 2, "{d:?}");
    assert!(d[0].contains("at most 4 preheat presets; `P5` is left out"));
    assert_eq!(s.choices.presets.len(), 4);
    assert_eq!(s.choices.presets[3].name, "P4");
    let src = format!(
        "home {{\n{}}}\n",
        (1..=5)
            .map(|i| format!(" macro \"M{i}\"\n"))
            .collect::<String>()
    );
    let (s, d) = p(&src);
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(d[0].contains("at most 4 macro buttons on Home; `M5` is left out"));
    assert_eq!(s.choices.home_macros.len(), 4);
    // A bad preset among good ones: the good ones replace the defaults.
    let (s, d) = p("preheat \"A\" hotend=1 bed=1\npreheat \"B\" hotend=99999 bed=1\n");
    assert_eq!(d.len(), 1);
    assert_eq!(s.choices.presets.len(), 1);
    assert_eq!(s.choices.presets[0].name, "A");
}

// ------------------------------------------------------- unknown and later

#[test]
fn settings_unknown_keys_properties_and_children_are_named_with_a_suggestion() {
    one(
        "jog-step 1 2 3 4",
        "unknown key `jog-step` (did you mean `jog-steps`?",
    );
    one(
        "display {\n brightnes 50\n}",
        "unknown key `brightnes` in `display` (did you mean `brightness`?",
    );
    one(
        "touch {\n swapxy #true\n}",
        "unknown key `swapxy` in `touch` (did you mean `swap-xy`?",
    );
    one(
        "home {\n makro \"X\"\n}",
        "unknown key `makro` in `home` (did you mean `macro`?",
    );
    one(
        "confirm cancle=#false",
        "unknown property `cancle` on `confirm` (did you mean `cancel`?",
    );
    one(
        "tune-steps spead=5",
        "unknown property `spead` on `tune-steps` (did you mean `speed`?",
    );
    one(
        "display {\n dim after=60\n}",
        "unknown property `after` on `dim` (did you mean `after-s`?",
    );
    one(
        "preheat \"PLA\" hotend=200 bed=60 chamber=40",
        "unknown property `chamber` on `preheat`",
    );
    one("theme \"paper\" {\n x 1\n}", "`theme` takes no children");
    one(
        "bed-heater \"bed\" \"plate\"",
        "`bed-heater` takes 1 argument",
    );
    // A good part of the node still applies.
    let s = one(
        "confirm cancel=#false bogus=#true",
        "unknown property `bogus`",
    );
    assert!(!s.choices.confirm.cancel);
}

#[test]
fn settings_keys_of_a_later_version_are_said_so_and_ignored() {
    for (src, key) in [
        ("display {\n scale 1.25\n}", "scale"),
        ("display {\n diagonal-in 5.0\n}", "diagonal-in"),
        ("home {\n panel \"job\"\n}", "panel"),
    ] {
        let s = one(
            src,
            &format!("`{key}` is not built yet in this version; ignored"),
        );
        assert_eq!(s, Settings::default(), "{src}");
    }
    // Outside its own block a later key is simply unknown.
    one("scale 1.25", "unknown key `scale`");
    // The rest of the block applies.
    let (s, d) = p("display {\n scale 2\n brightness 40\n}\n");
    assert_eq!(d.len(), 1);
    assert_eq!(s.display.levels.full, 40);
}

// ------------------------------------------------------- the stop and Recover

#[test]
fn settings_cannot_touch_the_stop() {
    for src in [
        "stop \"off\"",
        "estop {\n taps 1\n}",
        "emergency-stop #false",
        "e_stop 1",
        "confirm stop=#false",
        "confirm estop=#false",
        "confirm emergency-stop=#false",
        "display {\n stop \"left\"\n}",
        "display {\n estop 3\n}",
        "touch {\n emergency-stop #false\n}",
        "touch {\n stop 1\n}",
        "display {\n dim stop=#false\n}",
        "home {\n stop \"x\"\n}",
    ] {
        let s = one(src, st::STOP_REFUSED);
        assert_eq!(s, Settings::default(), "{src}");
    }
}

#[test]
fn settings_recover_always_asks() {
    for src in [
        "confirm recover=#false",
        "confirm recover=#true",
        "confirm recover=\"no\"",
    ] {
        let s = one(src, st::RECOVER_REFUSED);
        assert_eq!(s, Settings::default(), "{src}: nothing set");
    }
    let s = one(
        "confirm cancel=#false recover=#false",
        "Recover always asks",
    );
    assert!(!s.choices.confirm.cancel);
}

// ------------------------------------------------------- the read

#[test]
fn settings_missing_default_file_is_silent_a_named_one_is_a_problem() {
    let dir = scratch("missing");
    let path = dir.join("gui.kdl");
    let (s, d) = st::load(&path, false);
    assert_eq!(s, Settings::default());
    assert!(d.is_empty());
    let (s, d) = st::load(&path, true);
    assert_eq!(s, Settings::default());
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(st::line(&d[0]).contains("cannot read the settings file: no such file"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_only_a_regular_file_is_read_and_never_blocks() {
    let dir = scratch("kinds");
    let fifo = dir.join("fifo.kdl");
    let ok = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(ok.success());
    let clock = kiseki_time::Clock::real();
    let t0 = clock.now();
    for (path, says) in [
        (fifo.as_path(), "it is a FIFO, not a regular file"),
        (dir.as_path(), "it is a directory, not a regular file"),
        (
            Path::new("/dev/null"),
            "it is a character device, not a regular file",
        ),
    ] {
        for named in [false, true] {
            let (s, d) = st::load(path, named);
            assert_eq!(s, Settings::default());
            assert_eq!(d.len(), 1, "{}: {d:?}", path.display());
            assert!(d[0].message.ends_with(says), "{:?}", d[0].message);
        }
    }
    assert!(clock.elapsed(t0) < Duration::from_secs(2), "a read waited");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_read_and_problems_are_bounded() {
    let dir = scratch("big");
    let big = dir.join("big.kdl");
    let mut src = "theme \"paper\"\n".to_string();
    src.push_str(&"/".repeat(st::MAX_BYTES - src.len() - 1));
    src.push('\n');
    assert_eq!(src.len(), 64 * 1024);
    std::fs::write(&big, &src).unwrap();
    let (s, d) = st::load(&big, false);
    assert!(d.is_empty(), "{d:?}");
    assert_eq!(s.theme, Theme::Paper);
    src.push('\n');
    std::fs::write(&big, &src).unwrap();
    let (s, d) = st::load(&big, false);
    assert_eq!(s, Settings::default());
    assert!(
        d.len() == 1 && d[0].message.ends_with("it is larger than 64 KiB"),
        "{d:?}"
    );
    let bin = dir.join("bin.kdl");
    std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
    let (_, d) = st::load(&bin, false);
    assert!(d.len() == 1 && d[0].message.ends_with("not UTF-8 text"));
    // 500 lines, 499 of them a problem: 20 said, then the count.
    let many = dir.join("many.kdl");
    std::fs::write(&many, "theme \"paper\"\n".repeat(500)).unwrap();
    let (s, d) = st::load(&many, false);
    assert_eq!(s.theme, Theme::Paper);
    assert_eq!(d.len(), st::MAX_PROBLEMS + 1);
    assert_eq!(d[st::MAX_PROBLEMS].message, "and 479 more problems");
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------- flags over the file

#[test]
fn settings_each_flag_beats_the_file() {
    let (file, d) = p(r#"
        display {
            device "/dev/fb1"
            backlight "none"
        }
        touch {
            device "none"
            swap-xy #true
            invert-x #true
            invert-y #true
        }
        theme "paper"
        performance "lite"
    "#);
    assert!(d.is_empty(), "{d:?}");
    // No flag: the file.
    let s = file.clone().with_flags(&st::Flags::default());
    assert_eq!(s, file);
    let flags = st::Flags {
        fb: Some("/dev/fb2".into()),
        fb_order: Some(kiseki_gui::frame::ChannelOrder::Bgr),
        backlight: Some("auto".into()),
        touch: Some("/dev/input/event9".into()),
        swap_xy: Some(false),
        invert_x: Some(false),
        invert_y: Some(false),
        theme: Some(Theme::Graphite),
        rotate: Some(kiseki_gui::rotate::Rotation::R270),
        performance: Some(kiseki_gui::perf::Level::Full),
    };
    let s = file.clone().with_flags(&flags);
    assert_eq!(s.display.rotate, kiseki_gui::rotate::Rotation::R270);
    // The rotation reaches the touch mapping.
    assert_eq!(
        s.touch.orientation.rotate,
        kiseki_gui::rotate::Rotation::R270
    );
    assert_eq!(s.performance, kiseki_gui::perf::Level::Full);
    assert_eq!(s.display.device, PathBuf::from("/dev/fb2"));
    assert_eq!(
        s.display.channel_order,
        kiseki_gui::frame::ChannelOrder::Bgr
    );
    assert_eq!(s.display.backlight, "auto");
    assert_eq!(s.touch.device, "/dev/input/event9");
    let o = s.touch.orientation;
    assert!(!o.swap_xy && !o.invert_x && !o.invert_y);
    assert_eq!(s.theme, Theme::Graphite);
    for key in [
        "display.device",
        "display.channel-order",
        "display.backlight",
        "touch.device",
        "touch.swap-xy",
        "touch.invert-x",
        "touch.invert-y",
        "theme",
        "display.rotate",
        "performance",
    ] {
        assert_eq!(s.source(key), From::Flag, "{key}");
    }
    // Each flag on its own wins only for its value.
    let s = file.clone().with_flags(&st::Flags {
        invert_y: Some(false),
        ..st::Flags::default()
    });
    let o = s.touch.orientation;
    assert!(o.swap_xy && o.invert_x && !o.invert_y);
    assert_eq!(s.source("touch.swap-xy"), From::File);
    assert_eq!(s.source("touch.invert-y"), From::Flag);
    // Without the file, a flag over the default.
    let s = Settings::default().with_flags(&st::Flags {
        swap_xy: Some(true),
        ..st::Flags::default()
    });
    assert!(s.touch.orientation.swap_xy);
    assert_eq!(s.source("touch.invert-x"), From::Default);
    let t = s.table();
    assert!(t.contains(&("touch.swap-xy", "#true".into(), From::Flag)));
    assert!(t.contains(&("display.device", "/dev/fb0".into(), From::Default)));
}

// ------------------------------------------------------- fuzz

/// xorshift64*: deterministic, seeded per case.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
        v[self.below(v.len())]
    }
}

const TOKENS: &[&str] = &[
    "{",
    "}",
    "\"",
    "\n",
    ";",
    " ",
    "=",
    "/-",
    "//",
    "/*",
    "*/",
    "(t)",
    "\\",
    "#true",
    "#false",
    "#null",
    "#nan",
    "#inf",
    "#-inf",
    "0",
    "-0.0",
    "1",
    "-1",
    "9999",
    "9999.5",
    "10000",
    "1e400",
    "1e-400",
    "0x10",
    "1_000",
    "0.0001",
    "100",
    "100.0001",
    "86400",
    "86401",
    "9",
    "\"home\"",
    "\"more\"",
    "\"files\"",
    "\"x\"",
    "\"\"",
    "r#\"a\"#",
    "é",
    "\u{7}",
    "\u{0}",
    "stop",
    "estop",
    "recover=#false",
    "label=",
    "after-s=",
    "to=",
    "hotend=",
    "bed=",
    "accent=",
    "display",
    "touch",
    "theme",
    "screens",
    "home",
    "macro",
    "panel",
    "preheat",
    "jog-steps",
    "extrude-steps",
    "tune-steps",
    "bed-heater",
    "confirm",
    "format-version",
    "layout",
    "performance",
    "rotate",
    "channel-order",
    "device",
    "brightness",
    "dim",
    "off",
    "swap-xy",
    "z=",
    "speed=",
    "flow=",
    "fan=",
    "cancel=",
    "\"PLA\"",
    "\"paper\"",
    "\"teal\"",
];

const NUMS: &[&str] = &[
    "0", "-0.0", "0.0005", "0.001", "0.01", "0.5", "1", "5", "9", "10", "50", "99.9", "100",
    "100.5", "215", "9999", "9999.0", "9999.01", "10000", "86400", "86401", "1e308", "-1e308",
    "#nan", "#inf", "#-inf", "-5", "\"7\"", "#true",
];

/// A node of the file, well formed or nearly, with random values.
fn node(r: &mut Rng) -> String {
    let n = |r: &mut Rng| NUMS[r.below(NUMS.len())].to_string();
    match r.below(14) {
        0 => format!(
            "preheat \"{}\" hotend={} bed={}\n",
            r.pick(&["PLA", "", "ABCDEFGHIJKLMNOP", "x\ty", "é"]),
            n(r),
            n(r)
        ),
        1 => format!("jog-steps {} {} {} {}\n", n(r), n(r), n(r), n(r)),
        2 => format!("extrude-steps {} {} {}\n", n(r), n(r), n(r)),
        3 => format!(
            "tune-steps z={} speed={} flow={} fan={}\n",
            n(r),
            n(r),
            n(r),
            n(r)
        ),
        4 => {
            let k = 1 + r.below(8);
            let w: Vec<String> = (0..k)
                .map(|_| {
                    format!(
                        "\"{}\"",
                        r.pick(&[
                            "home",
                            "files",
                            "move",
                            "heat",
                            "calibrate",
                            "more",
                            "hom",
                            ""
                        ])
                    )
                })
                .collect();
            format!("screens {}\n", w.join(" "))
        }
        5 => {
            let k = r.below(7);
            let m: Vec<String> = (0..k)
                .map(|_| {
                    format!(
                        " macro \"{}\" label=\"{}\"\n",
                        r.pick(&["load", "PARK", "a-b", "", "Z_9"]),
                        r.pick(&["L", "", "abcdefghijklmnopqrstuvwxyz", "é"])
                    )
                })
                .collect();
            format!("home {{\n{}}}\n", m.concat())
        }
        6 => format!(
            "display {{\n brightness {}\n dim after-s={} to={}\n off after-s={} while-printing={}\n}}\n",
            n(r),
            n(r),
            n(r),
            n(r),
            r.pick(&["#true", "#false", "1"])
        ),
        7 => format!(
            "confirm cancel={} recover={} {}=#false\n",
            r.pick(&["#true", "#false", "0"]),
            r.pick(&["#true", "#false"]),
            r.pick(&["delete", "stop", "estop", "reload", "print"])
        ),
        8 => format!(
            "theme \"{}\" accent=\"{}\"\n",
            r.pick(&["graphite", "paper", "dark"]),
            r.pick(&["blue", "violet", "teal", "magenta", "slate", "red"])
        ),
        9 => format!(
            "touch {{\n device \"{}\"\n swap-xy {}\n}}\n",
            r.pick(&["auto", "none", "", "/dev/input/event0"]),
            r.pick(&["#true", "#false", "2"])
        ),
        10 => format!("format-version {}\n", n(r)),
        11 => format!("bed-heater \"{}\"\n", r.pick(&["bed", "a.b", "", "plate"])),
        12 => format!("display {{\n dim {}\n off {}\n}}\n", n(r), n(r)),
        _ => format!("{} {}\n", r.pick(TOKENS), r.pick(TOKENS)),
    }
}

/// What must hold whatever the file says.
fn holds(s: &Settings, src: &str) {
    let c = &s.choices;
    let ctx = || format!("input {src:?}");
    assert!(
        !c.presets.is_empty() && c.presets.len() <= st::MAX_PRESETS,
        "{}",
        ctx()
    );
    for p in &c.presets {
        for t in [p.hotend, p.bed] {
            assert!(t.is_finite() && (0.0..=9999.0).contains(&t), "{}", ctx());
        }
        let n = p.name.chars().count();
        assert!((1..=st::MAX_PRESET_NAME).contains(&n), "{}", ctx());
    }
    for (v, count) in [(&c.jog_steps, 4), (&c.e_steps, 3)] {
        assert_eq!(v.len(), count, "{}", ctx());
        assert!(
            v.iter().all(|x| x.is_finite() && *x > 0.0 && *x <= 100.0),
            "{}",
            ctx()
        );
        assert!(v.windows(2).all(|w| w[0] < w[1]), "{}", ctx());
    }
    assert!((0.001..=1.0).contains(&c.z_step), "{}", ctx());
    for v in [c.speed_step, c.flow_step, c.fan_step] {
        assert!((1.0..=100.0).contains(&v), "{}", ctx());
    }
    assert!(c.screens.contains(&Screen::Home), "{}", ctx());
    assert!(c.screens.contains(&Screen::More), "{}", ctx());
    for (i, x) in c.screens.iter().enumerate() {
        assert!(!c.screens[i + 1..].contains(x), "{}", ctx());
    }
    assert!(
        (st::DRAG_PX.0..=st::DRAG_PX.1).contains(&f64::from(c.drag_px)),
        "{}",
        ctx()
    );
    assert!(s.display.levels.full >= st::MIN_BRIGHTNESS, "{}", ctx());
    assert!(s.display.levels.dim >= st::MIN_DIM, "{}", ctx());
    assert!(s.display.levels.dim <= s.display.levels.full, "{}", ctx());
    if let Some(t) = s.display.dim.off_after {
        assert!(t.as_secs_f64() >= st::OFF_AFTER_S.0, "{}", ctx());
    }
    assert!(c.home_macros.len() <= st::MAX_MACROS, "{}", ctx());
    for m in &c.home_macros {
        assert!(
            !m.name.is_empty()
                && m.name
                    .chars()
                    .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_'),
            "{}",
            ctx()
        );
        let n = m.label.chars().count();
        assert!((1..=st::MAX_LABEL).contains(&n), "{}", ctx());
    }
    let l = s.display.levels;
    assert!(
        (1..=100).contains(&l.full) && (1..=100).contains(&l.dim),
        "{}",
        ctx()
    );
    for t in [s.display.dim.dim_after, s.display.dim.off_after]
        .into_iter()
        .flatten()
    {
        assert!(
            t >= Duration::from_secs(10) && t <= Duration::from_secs(86_400),
            "{}",
            ctx()
        );
    }
    assert!(!s.display.device.as_os_str().is_empty(), "{}", ctx());
    assert!(
        !s.display.backlight.is_empty() && !s.touch.device.is_empty(),
        "{}",
        ctx()
    );
    // The table and the lines never panic either.
    assert_eq!(s.table().len(), st::ROWS.len());
}

fn run(src: &str) {
    let (s, d) = st::parse(Path::new("/f/gui.kdl"), src);
    for x in &d {
        let _ = st::line(x);
    }
    holds(&s, src);
}

#[test]
fn settings_fuzz_mutated_examples_never_panic_and_hold_the_limits() {
    let base = example();
    let lines: Vec<&str> = base.lines().collect();
    // The example is long: 800 cases (the parse dominates).
    for case in 0..800u64 {
        let mut r = Rng::new(case + 1);
        let mut v: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
        for _ in 0..1 + r.below(6) {
            let i = r.below(v.len());
            match r.below(7) {
                0 => {
                    v.remove(i);
                }
                1 => v.insert(i, node(&mut r)),
                2 => {
                    let l = v[i].clone();
                    v.insert(i, l);
                }
                3 => {
                    let j = r.below(v.len());
                    v.swap(i, j);
                }
                4 => {
                    // Replace a number in the line.
                    let l = &v[i];
                    if let Some(at) = l.find(|c: char| c.is_ascii_digit()) {
                        let end = l[at..]
                            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                            .map_or(l.len(), |e| at + e);
                        let num = r.pick(NUMS);
                        v[i] = format!("{}{num}{}", &l[..at], &l[end..]);
                    }
                }
                5 => {
                    // Cut the line at a char boundary and splice a token.
                    let l = &v[i];
                    let cuts: Vec<usize> = l.char_indices().map(|(k, _)| k).collect();
                    let at = if cuts.is_empty() {
                        0
                    } else {
                        cuts[r.below(cuts.len())]
                    };
                    v[i] = format!("{}{}{}", &l[..at], r.pick(TOKENS), &l[at..]);
                }
                _ => {
                    // Uncomment a line.
                    v[i] = v[i].replacen("// ", "", 1);
                }
            }
            if v.is_empty() {
                v.push(String::new());
            }
        }
        run(&v.join("\n"));
    }
}

#[test]
fn settings_fuzz_token_soups_never_panic_and_hold_the_limits() {
    for case in 0..4000u64 {
        let mut r = Rng::new(0xA5A5_0000 + case);
        let mut src = String::new();
        for _ in 0..r.below(40) {
            match r.below(4) {
                0 => src.push_str(&node(&mut r)),
                1 => {
                    // A random char (any scalar value).
                    let c = char::from_u32((r.next() % 0x11_0000) as u32).unwrap_or('?');
                    src.push(c);
                }
                _ => {
                    src.push_str(r.pick(TOKENS));
                    src.push(' ');
                }
            }
        }
        run(&src);
    }
    // Deep nesting and long lines.
    run(&"display {".repeat(200));
    run(&format!("screens {}", "\"home\" ".repeat(5000)));
    run(&"preheat \"P\" hotend=1 bed=1\n".repeat(2000));
}

#[test]
fn settings_fuzz_well_formed_nodes_hold_the_limits() {
    for case in 0..3000u64 {
        let mut r = Rng::new(0x5EED_0000 + case);
        let src: String = (0..1 + r.below(12)).map(|_| node(&mut r)).collect();
        run(&src);
    }
}

// ------------------------------------------------------- rotate, performance, layout

/// Each bad value of the new keys: one problem, the default kept.
#[test]
fn settings_rotate_performance_and_layout_bad_values() {
    use kiseki_gui::layout::{Name, Panel};
    for (src, want) in [
        ("display {\n rotate 45\n}", "not a quarter turn"),
        (
            "display {\n channel-order \"gbr\"\n}",
            "unknown value \"gbr\"",
        ),
        ("display {\n rotate \"90\"\n}", ""),
        ("display {\n rotate -90\n}", "not a quarter turn"),
        ("performance \"fast\"", "unknown value \"fast\""),
        ("performance 3", ""),
        ("layout \"huge\" {\n}", "neither a size class nor a size"),
        ("layout \"0x0\" {\n}", "neither a size class nor a size"),
        ("layout {\n}", "needs a name"),
        (
            "layout \"small\" {\n rail \"top\"\n}",
            "unknown value \"top\"",
        ),
        (
            "layout \"small\" {\n move columns=1 {\n panel \"job\"\n }\n}",
            "only home and heat",
        ),
        ("layout \"small\" {\n hom {\n}\n}", "unknown key `hom`"),
        (
            "layout \"small\" {\n home columns=0 {\n panel \"job\"\n }\n}",
            "outside 1..=4",
        ),
        (
            "layout \"small\" {\n home columns=5 {\n panel \"job\"\n }\n}",
            "outside 1..=4",
        ),
        (
            "layout \"small\" {\n home columns=-1 {\n panel \"job\"\n }\n}",
            "outside 1..=4",
        ),
        ("layout \"small\" {\n home {\n }\n}", "names no panel"),
        (
            "layout \"small\" {\n stop \"big\"\n}",
            "cannot be changed by settings",
        ),
    ] {
        let (s, d) = p(src);
        assert_eq!(d.len(), 1, "{src:?}: {d:#?}");
        assert!(d[0].contains(want), "{src:?}: {:?} lacks {want:?}", d[0]);
        assert_eq!(s.display.rotate, kiseki_gui::rotate::Rotation::R0, "{src}");
        assert_eq!(s.performance, kiseki_gui::perf::Level::Auto, "{src}");
        assert!(
            s.choices.layouts.iter().all(|b| b.home.is_none()),
            "{src}: {:?}",
            s.choices.layouts
        );
    }
    // A panel unknown or named twice: left out, the rest kept.
    let (s, d) = p(
        "layout \"small\" {\n home columns=2 {\n panel \"job\"\n panel \"jobs\"\n panel \"job\"\n panel \"heaters\" tall=1\n }\n}",
    );
    assert_eq!(d.len(), 3, "{d:#?}");
    assert!(
        d[0].contains("unknown panel \"jobs\"") && d[0].contains("did you mean"),
        "{}",
        d[0]
    );
    assert!(d[1].contains("named twice"), "{}", d[1]);
    let h = s.choices.layouts[0].home.as_ref().unwrap();
    assert_eq!(
        h.panels
            .iter()
            .map(|n| (n.panel, n.tall))
            .collect::<Vec<_>>(),
        vec![(Panel::Job, false), (Panel::Heaters, false)]
    );
    // A Heat panel is not a Home panel.
    one(
        "layout \"small\" {\n heat {\n panel \"job\"\n panel \"target\"\n }\n}",
        "unknown panel \"job\"",
    );
    // A second block of one name: the first counts.
    let (s, d) = p("layout \"small\" {\n rail \"none\"\n}\nlayout \"small\" {\n rail \"left\"\n}");
    assert_eq!(d.len(), 1, "{d:#?}");
    assert_eq!(s.choices.layouts.len(), 1);
    assert_eq!(
        s.choices.layouts[0].name,
        Name::Class(kiseki_gui::layout::Class::Small)
    );
    assert_eq!(s.choices.layouts[0].rail, kiseki_gui::layout::Rail::None);
}

/// The example file's commented layout blocks, uncommented: no problem,
/// and every panel they name fits at its size (the 480 x 272 one too, in
/// the compact forms; while a line shows, the job and the heaters).
#[test]
fn settings_example_layout_fits() {
    let src: String = example()
        .lines()
        .skip_while(|l| !l.starts_with("// layout "))
        .map(|l| l.strip_prefix("// ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(src.starts_with("layout \"480x272\""), "{src}");
    let (s, d) = p(&src);
    assert!(d.is_empty(), "{d:#?}");
    let lines = |d: &[kiseki_kdl::Diagnostic]| d.iter().map(st::line).collect::<Vec<_>>();
    let (a, d) = kiseki_gui::layout::resolve(&s.choices.layouts, (480, 272), 0);
    let d: Vec<_> = d
        .into_iter()
        .filter(|d| !d.message.contains("another display"))
        .collect();
    assert!(d.is_empty(), "{:#?}", lines(&d));
    assert_eq!(a.home.unwrap().cells.len(), 3);
    assert_eq!(a.home_lined.unwrap().cells.len(), 2);
    let (a, d) = kiseki_gui::layout::resolve(&s.choices.layouts, (1024, 600), 0);
    let d: Vec<_> = d
        .into_iter()
        .filter(|d| !d.message.contains("another display"))
        .collect();
    assert!(d.is_empty(), "{:#?}", lines(&d));
    assert_eq!(a.home.unwrap().cells.len(), 3);
    assert_eq!(a.heat.unwrap().cells.len(), 2);
}

/// `ks-gui --check-settings --size WxH` reports what does not fit that
/// display (the panel, the room it has and what it is short of) and
/// exits 1; without a problem, 0; `--size` alone is a usage error.
#[test]
fn check_settings_reports_the_fit_for_a_size() {
    let dir = std::env::temp_dir().join(format!("ks-gui-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("gui.kdl");
    std::fs::write(
        &file,
        "layout \"small\" {\n home columns=4 {\n  panel \"job\"\n  panel \"heaters\"\n }\n}\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_ks-gui"))
            .args(args)
            .env("XDG_RUNTIME_DIR", &dir)
            .output()
            .unwrap()
    };
    let f = file.to_str().unwrap();
    let o = run(&["--settings", f, "--check-settings", "--size", "480x272"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("480x272, drawn 480x272 (small)"), "{out}");
    assert!(
        out.contains("problem: ")
            && out.contains("panel \"job\" does not fit")
            && out.contains("px too narrow"),
        "{out}"
    );
    let o = run(&["--settings", f, "--check-settings", "--size", "800x480"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    let o = run(&["--settings", f, "--size", "800x480"]);
    assert_eq!(o.status.code(), Some(64));
    let _ = std::fs::remove_dir_all(&dir);
}
