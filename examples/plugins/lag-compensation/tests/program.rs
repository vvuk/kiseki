// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The program alone: started by hand, and with a daemon played by the test.

use kiseki_ext::kiseki_api::ext::{FRAME_HEADER, FrameKind, frame_header, parse_frame_header};
use serde_json::{Value, json};
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;

/// Started by hand, it says that Kiseki starts it.
#[test]
fn it_does_not_run_by_hand() {
    let r = std::process::Command::new(env!("CARGO_BIN_EXE_lag_compensation"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&r.stderr);
    assert!(
        !r.status.success() && said.contains("the daemon starts it"),
        "{said}"
    );
}

/// The daemon's side of the connection.
struct Daemon {
    stream: UnixStream,
    /// The gain that the motor has.
    gain: f64,
    /// Refuse to set it: the print went on without the command.
    too_late: bool,
    sets: usize,
}

impl Daemon {
    fn send(&mut self, m: &Value) {
        let t = m.to_string();
        let h = frame_header(FrameKind::Text, t.len()).unwrap();
        self.stream.write_all(&h).unwrap();
        self.stream.write_all(t.as_bytes()).unwrap();
    }

    fn objects(&self) -> Value {
        let motor = json!({
            "motor": "stepper-x", "tag": "0.001", "uses_position": false, "muted": null,
            "controls": {"gain": self.gain, "enabled": 1.0}, "held_back": null,
            "violations": 0, "last_violation": null,
        });
        let stage = json!({
            "name": "lag", "kind": "motor-offset", "error": null, "motors": [motor], "gone": [],
        });
        json!({"lag_compensation": {"stages": [stage]}, "machine": {"state": "ready"}})
    }

    /// Answer what the program asks for until it sends `last`: that message.
    fn until(&mut self, last: impl Fn(&Value) -> bool) -> Value {
        loop {
            let mut h = [0; FRAME_HEADER];
            self.stream.read_exact(&mut h).unwrap();
            let (kind, n) = parse_frame_header(h).unwrap();
            let mut b = vec![0; n];
            self.stream.read_exact(&mut b).unwrap();
            if kind == FrameKind::Binary {
                continue;
            }
            let m: Value = serde_json::from_slice(&b).unwrap();
            let result = match m["method"].as_str() {
                Some("ext.hello") => json!({
                    "now": 1.0, "lockstep": false, "options": {"lag": "stepper-x=0.001"},
                }),
                Some("objects.get" | "objects.subscribe") => {
                    let o = self.objects();
                    let o = json!({"ext.lag_compensation": o["lag_compensation"], "machine": o["machine"]});
                    json!({"seq": 1, "generation": 1, "objects": o})
                }
                Some("stage.set") => {
                    self.sets += 1;
                    if self.too_late {
                        let e = json!({"code": "cancelled", "message": "not done"});
                        self.send(&json!({"id": m["id"], "error": e}));
                        continue;
                    }
                    if let Some(g) = m["params"]["controls"]["gain"].as_f64() {
                        self.gain = g;
                    }
                    json!({})
                }
                _ => json!({}),
            };
            if last(&m) {
                return m;
            }
            if m["method"].is_string() && m["id"].is_u64() {
                self.send(&json!({"id": m["id"], "result": result}));
            }
        }
    }

    /// `LAG_GAIN GAIN=<gain>` in the session `id`: its answer.
    fn lag_gain(&mut self, id: u64, gain: f64) -> Value {
        self.send(&json!({
            "id": id,
            "method": "ext.invoke",
            "params": {"command": "LAG_GAIN", "params": {"GAIN": gain}, "session": id},
        }));
        self.until(|m| m["method"].is_null() && m["id"] == id)
    }
}

/// A gain that came too late for the print is not set a moment later by the
/// loop that puts right what differs.
#[test]
fn a_gain_that_came_too_late_is_forgotten() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_lag_compensation"))
        .stdin(std::os::fd::OwnedFd::from(theirs))
        .process_group(0)
        .spawn()
        .unwrap();
    let mut d = Daemon {
        stream: ours,
        gain: 1.0,
        too_late: false,
        sets: 0,
    };
    let waits = |m: &Value| m["method"] == "ext.yield";
    d.until(waits);
    let r = d.lag_gain(1001, 0.5);
    assert!(r["error"].is_null(), "{r}");
    assert_eq!((d.gain, d.sets), (0.5, 1));
    d.too_late = true;
    let r = d.lag_gain(1002, 0.8);
    assert!(!r["error"].is_null(), "{r}");
    assert_eq!(d.sets, 2);
    d.too_late = false;
    // The next look comes after the command, before the next one.
    d.until(waits);
    let r = d.lag_gain(1003, 0.5);
    assert!(r["error"].is_null(), "{r}");
    assert_eq!((d.gain, d.sets), (0.5, 2), "it is what is set already");
    drop(d);
    program.wait().unwrap();
}
