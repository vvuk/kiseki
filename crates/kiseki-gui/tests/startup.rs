// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Nothing in the settings file keeps `ks-gui`, and so its stop, from
//! starting. Every key of the file, given a bad value (a wrong type, out
//! of range, a device that does not open, a name of the stop), is
//! started through what `ks-gui` starts with ([`kiseki_gui::start`]):
//! the framebuffer (only `/dev/fb0` opens here), the backlight (an empty
//! sysfs), the touch device (none opens), then the screens, the touch
//! thread with the stop's connection (scripted) and the reader. Each
//! must draw, say its problems on This display, and send the stop at
//! two taps on its rectangle. One case per test (one Slint platform per
//! process); a last test checks that the cases name every key.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiseki_api::{API_VERSION, Call, Hello, ServerMessage};
use kiseki_cli::client::{Res, Transport};
use kiseki_gui::backend::Memory;
use kiseki_gui::frame::PixelFormat;
use kiseki_gui::platform::Input;
use kiseki_gui::settings as st;
use kiseki_gui::start::{self, Launch};
use kiseki_gui::ui;
use kiseki_time::Clock;
use slint::ComponentHandle as _;

/// A scripted connection to the daemon: a hello, then what is sent.
struct Fake {
    sent: Arc<Mutex<Vec<Call>>>,
    incoming: VecDeque<ServerMessage>,
    clock: Clock,
}

impl Transport for Fake {
    fn send(&mut self, call: &Call) -> Res<u64> {
        let mut s = self.sent.lock().unwrap();
        s.push(call.clone());
        Ok(s.len() as u64)
    }
    fn poll(&mut self, _wait: Duration) -> Res<Option<ServerMessage>> {
        Ok(self.incoming.pop_front())
    }
    fn clock(&self) -> Clock {
        self.clock.clone()
    }
}

fn hello() -> ServerMessage {
    ServerMessage::Hello(Hello {
        kind: "hello".into(),
        api: API_VERSION,
        daemon: "0".into(),
        printer: "p".into(),
        instance: "i".into(),
        methods: vec![],
    })
}

/// Start with the settings file `src` at 800 x 480; then two taps on
/// the stop. Panics unless it draws, says its problems and stops.
fn starts_and_stops(src: &str) {
    let clock = kiseki_time::World::new(1);
    let (set, diags) = st::parse(Path::new("/x/gui.kdl"), src);
    let mut problems: Vec<String> = diags.iter().map(st::line).collect();
    // The framebuffer: only the default opens.
    let (fb, dev, p) = start::framebuffer(&set, |p| {
        if p == Path::new("/dev/fb0") {
            Ok(Memory::new(800, 480, PixelFormat::Xrgb8888))
        } else {
            Err(format!("{}: No such file or directory", p.display()))
        }
    })
    .unwrap_or_else(|e| panic!("{src:?}: no framebuffer: {e}"));
    assert_eq!(dev, Path::new("/dev/fb0"));
    problems.extend(p);
    // The backlight: an empty sysfs (none found, none opens).
    let root = std::env::temp_dir().join(format!("ks-gui-startup-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let (light, p, _warnings) = start::backlight(&set, false, &root);
    problems.extend(p);
    let light_from_file = set.source("display.backlight") == st::From::File;
    // The touch device: none opens.
    let (touch, p) = start::touch_source(&set, false, |p| {
        Err(format!("{}: No such file or directory", p.display()))
    });
    problems.extend(p);
    let sent: Arc<Mutex<Vec<Call>>> = Arc::default();
    let (s2, c2) = (sent.clone(), clock.clone());
    let stop: kiseki_tui::stop::Connector = Box::new(move || {
        Ok(Some(Box::new(Fake {
            sent: s2.clone(),
            incoming: VecDeque::from([hello()]),
            clock: c2.clone(),
        }) as Box<dyn Transport + Send>))
    });
    let read = Arc::new(Mutex::new(false));
    let r2 = read.clone();
    // The layout's problems are found for this display's size, when the
    // screens are built.
    let n = problems.len()
        + kiseki_gui::layout::resolve(
            &set.choices.layouts,
            (800, 480),
            set.choices.home_macros.len(),
        )
        .1
        .len();
    let running = start::launch(
        Launch {
            clock: clock.clone(),
            backend: Box::new(fb),
            set,
            problems,
            requests: None,
            light,
            light_from_file,
            stop,
            touch,
            preview: false,
        },
        move |_clock, _src, _size, _orient, touches| {
            *r2.lock().unwrap() = true;
            touches.device(true);
            Ok(())
        },
        |_m| {},
    )
    .unwrap_or_else(|e| panic!("{src:?}: did not start: {e}"));
    let mut gui = running.gui;
    assert!(
        *read.lock().unwrap(),
        "{src:?}: the touch reader was not started"
    );
    gui.render().unwrap();
    // This display says the problems.
    let said = gui.app().global::<ui::More>().get_settings().to_string();
    // Every case but the empty file is a bad value: a problem.
    if src.is_empty() {
        assert!(said.contains("no problems"), "{src:?}: {said}");
    } else {
        assert!(n > 0, "{src:?}: no problem reported");
        assert!(
            !said.contains("no problems"),
            "{src:?}: {n} problems, but: {said}"
        );
    }
    // Two taps on the stop: the estop is sent.
    let a = gui.app();
    let (x, y) = (
        a.get_stop_x() + a.get_stop_w() / 2.0,
        a.get_stop_y() + a.get_stop_h() / 2.0,
    );
    let t = &running.touches;
    // The line connects in the background: let it come up first.
    clock.sleep(Duration::from_millis(500));
    for _ in 0..2 {
        t.input(Input::Press { x, y });
        clock.sleep(Duration::from_millis(60));
        t.input(Input::Release { x, y });
        clock.sleep(Duration::from_millis(200));
    }
    for _ in 0..100 {
        if sent.lock().unwrap().contains(&Call::Estop) {
            break;
        }
        clock.sleep(Duration::from_millis(20));
    }
    assert_eq!(
        sent.lock()
            .unwrap()
            .iter()
            .filter(|c| **c == Call::Estop)
            .count(),
        1,
        "{src:?}: two taps on the stop did not send it"
    );
    t.quit();
}

/// The cases: the key (dotted as `--check-settings` shows it) and a
/// file giving it a bad value.
const CASES: &[(&str, &str)] = &[
    ("none", ""),
    ("garbage", "display { brightness 80 \n }} ]]] \u{1}"),
    ("format-version", "format-version 7"),
    ("display", "display 3"),
    ("display.device", "display {\n device \"/dev/fb9\"\n}"),
    ("display.device", "display {\n device \"\"\n}"),
    (
        "display.backlight",
        "display {\n backlight \"/sys/class/backlight/typo\"\n}",
    ),
    ("display.backlight", "display {\n backlight 5\n}"),
    ("display.brightness", "display {\n brightness 0\n}"),
    ("display.brightness", "display {\n brightness \"max\"\n}"),
    ("display.dim", "display {\n dim \"soon\"\n}"),
    ("display.dim.after-s", "display {\n dim after-s=1\n}"),
    ("display.dim.to", "display {\n dim to=0\n}"),
    ("display.dim.to", "display {\n brightness 20\n dim to=90\n}"),
    ("display.off", "display {\n off 3\n}"),
    (
        "display.off.after-s",
        "display {\n off after-s=1 while-printing=#true\n}",
    ),
    (
        "display.off.while-printing",
        "display {\n off while-printing=\"yes\"\n}",
    ),
    ("display.rotate", "display {\n rotate 45\n}"),
    ("display.scale", "display {\n scale 2\n}"),
    ("display.diagonal-in", "display {\n diagonal-in 7\n}"),
    ("touch", "touch \"x\""),
    ("touch.device", "touch {\n device \"/dev/input/event99\"\n}"),
    ("touch.device", "touch {\n device 1\n}"),
    ("touch.swap-xy", "touch {\n swap-xy 1\n}"),
    ("touch.invert-x", "touch {\n invert-x \"no\"\n}"),
    ("touch.invert-y", "touch {\n invert-y 0.5\n}"),
    ("touch.drag-px", "touch {\n drag-px 400\n}"),
    ("theme", "theme \"neon\""),
    ("theme.accent", "theme \"paper\" accent=\"plaid\""),
    ("screens", "screens \"heat\" \"nowhere\""),
    ("screens", "screens \"stop\""),
    ("home", "home 3"),
    ("home.macro", "home {\n macro \"\"\n}"),
    ("home.macro.label", "home {\n macro \"PARK\" label=3\n}"),
    ("home.macro.ask", "home {\n macro \"PARK\" ask=\"y\"\n}"),
    ("home.panel", "home {\n panel \"x\"\n}"),
    ("preheat", "preheat"),
    ("preheat.hotend", "preheat \"PLA\" hotend=10000 bed=60"),
    ("preheat.bed", "preheat \"PLA\" hotend=200 bed=\"hot\""),
    ("jog-steps", "jog-steps -1 0 \"x\""),
    ("extrude-steps", "extrude-steps 100000"),
    ("tune-steps", "tune-steps 4"),
    ("tune-steps.z", "tune-steps z=0"),
    ("tune-steps.speed", "tune-steps speed=1000"),
    ("tune-steps.flow", "tune-steps flow=\"x\""),
    ("tune-steps.fan", "tune-steps fan=-5"),
    ("bed-heater", "bed-heater 5"),
    ("confirm", "confirm 1"),
    ("confirm.cancel", "confirm cancel=1"),
    ("confirm.delete", "confirm delete=\"no\""),
    ("confirm.all-off", "confirm all-off=0"),
    ("confirm.print", "confirm print=\"x\""),
    ("confirm.reconnect", "confirm reconnect=2"),
    ("confirm.reload", "confirm reload=\"maybe\""),
    ("confirm.macros", "confirm macros=3"),
    ("confirm.recover", "confirm recover=#false"),
    ("performance", "performance 1"),
    ("performance", "performance \"fast\""),
    ("layout", "layout \"x\""),
    ("layout", "layout \"small\" \"medium\""),
    ("layout.rail", "layout \"medium\" {\n rail \"top\"\n}"),
    (
        "layout.home",
        "layout \"medium\" {\n home columns=2 {\n panel \"jobs\"\n }\n}",
    ),
    (
        "layout.home",
        "layout \"medium\" {\n home columns=2 {\n panel \"job\"\n panel \"job\"\n }\n}",
    ),
    (
        "layout.home",
        "layout \"medium\" {\n home columns=0 {\n panel \"job\"\n }\n}",
    ),
    (
        "layout.home",
        "layout \"medium\" {\n home columns=4 {\n panel \"job\"\n panel \"heaters\"\n }\n}",
    ),
    (
        "layout.heat",
        "layout \"800x480\" {\n heat columns=2 {\n panel \"target\" tall=#true\n panel \"heaters\"\n }\n}",
    ),
    (
        "layout.heat",
        "layout \"1024x600\" {\n heat {\n panel \"heaters\"\n }\n}",
    ),
    ("estop", "estop #true"),
    (
        "display.channel-order",
        "display {\n channel-order \"gbr\"\n}",
    ),
    (
        "all",
        "format-version 1\ndisplay {\n device \"/dev/fb3\"\n backlight \"/nope\"\n \
         brightness 1\n dim after-s=0 to=0\n off after-s=0 while-printing=#true\n}\n\
         touch {\n device \"/dev/input/nope\"\n swap-xy 2\n drag-px 0\n}\n\
         theme 4 accent=5\nscreens\nhome {\n macro \"STOP\" ask=1\n}\n\
         confirm cancel=1 macros=2\n",
    ),
];

macro_rules! cases {
    ($($name:ident: $i:literal;)*) => {
        $(
            #[test]
            fn $name() {
                starts_and_stops(CASES[$i].1);
            }
        )*
    };
}

cases! {
    starts_0: 0; starts_1: 1; starts_2: 2; starts_3: 3; starts_4: 4;
    starts_5: 5; starts_6: 6; starts_7: 7; starts_8: 8; starts_9: 9;
    starts_10: 10; starts_11: 11; starts_12: 12; starts_13: 13; starts_14: 14;
    starts_15: 15; starts_16: 16; starts_17: 17; starts_18: 18; starts_19: 19;
    starts_20: 20; starts_21: 21; starts_22: 22; starts_23: 23; starts_24: 24;
    starts_25: 25; starts_26: 26; starts_27: 27; starts_28: 28; starts_29: 29;
    starts_30: 30; starts_31: 31; starts_32: 32; starts_33: 33; starts_34: 34;
    starts_35: 35; starts_36: 36; starts_37: 37; starts_38: 38; starts_39: 39;
    starts_40: 40; starts_41: 41; starts_42: 42; starts_43: 43; starts_44: 44;
    starts_45: 45; starts_46: 46; starts_47: 47; starts_48: 48; starts_49: 49;
    starts_50: 50; starts_51: 51; starts_52: 52; starts_53: 53; starts_54: 54;
    starts_55: 55; starts_56: 56; starts_57: 57; starts_58: 58; starts_59: 59;
    starts_60: 60; starts_61: 61; starts_62: 62; starts_63: 63; starts_64: 64;
    starts_65: 65; starts_66: 66; starts_67: 67; starts_68: 68; starts_69: 69;
}

/// The cases name every key and property the file knows, and each has
/// its test.
#[test]
fn the_cases_name_every_key() {
    assert_eq!(CASES.len(), 70, "a case without its test (cases! above)");
    let named = |k: &str| CASES.iter().any(|(c, _)| *c == k);
    let mut missing = Vec::new();
    let groups: [(&str, &[&str]); 10] = [
        ("layout.", &st::LAYOUT_KEYS),
        ("", &st::KEYS),
        ("display.", &st::DISPLAY_KEYS),
        ("touch.", &st::TOUCH_KEYS),
        ("home.", &st::HOME_KEYS),
        ("confirm.", &st::CONFIRM_PROPS),
        ("tune-steps.", &st::TUNE_PROPS),
        ("home.macro.", &st::MACRO_PROPS),
        ("display.dim.", &st::DIM_PROPS),
        ("display.off.", &st::OFF_PROPS),
    ];
    for (prefix, keys) in groups {
        for k in keys {
            let key = format!("{prefix}{k}");
            if !named(&key) {
                missing.push(key);
            }
        }
    }
    for k in ["theme.accent", "preheat.hotend", "preheat.bed"] {
        if !named(k) {
            missing.push(k.into());
        }
    }
    assert!(missing.is_empty(), "no case for {missing:?}");
}

/// A display under the smallest glance (120 x 120) starts (the stop and
/// one line) and says so in the log.
#[test]
fn a_display_under_the_smallest_glance_is_logged() {
    let clock = kiseki_time::World::new(1);
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = said.clone();
    let running = start::launch(
        Launch {
            clock: clock.clone(),
            backend: Box::new(Memory::new(128, 64, PixelFormat::Rgb565)),
            set: st::Settings::default(),
            problems: vec![],
            requests: None,
            light: None,
            light_from_file: false,
            stop: Box::new(|| Ok(None)),
            touch: None,
            preview: true,
        },
        |_clock, _src, _size, _orient, _touches| Ok(()),
        move |m| s2.lock().unwrap().push(m),
    )
    .unwrap();
    let mut gui = running.gui;
    gui.render().unwrap();
    assert!(gui.app().get_glance_bare());
    let said = said.lock().unwrap().clone();
    assert!(
        said.iter()
            .any(|m| m.contains("128x64") && m.contains("under the smallest glance")),
        "{said:?}"
    );
    running.touches.quit();
}
