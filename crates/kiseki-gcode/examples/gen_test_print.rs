// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Writes `printers/test-print.gcode`: a generated slicer-like test print
//! (motion and extrusion only; progress and display lines exercise the
//! default unknown-command policy, which skips them). Per layer: two perimeters of a 20 mm circle
//! with 0.1 mm chords, a small 2 mm boss with 0.05 mm chords (slicer
//! "arcs"), a rounded square island, zig-zag infill, retractions and
//! z-hop travel between them.
//!
//! `cargo run -p kiseki-gcode --example gen_test_print > printers/test-print.gcode`
#![allow(clippy::print_stdout)]

use std::fmt::Write as _;

struct G {
    out: String,
    e: f64,
    at: [f64; 2],
}

impl G {
    fn line(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }
    fn travel(&mut self, x: f64, y: f64, z: f64) {
        // Retract, hop, travel, lower, unretract.
        self.e -= 0.8;
        let e = self.e;
        let _ = writeln!(self.out, "G1 E{e:.5} F2400");
        let _ = writeln!(self.out, "G0 Z{:.3} F6000", z + 0.4);
        let _ = writeln!(self.out, "G0 X{x:.3} Y{y:.3} F12000");
        let _ = writeln!(self.out, "G0 Z{z:.3} F6000");
        self.e += 0.8;
        let e = self.e;
        let _ = writeln!(self.out, "G1 E{e:.5} F2400");
        self.at = [x, y];
    }
    fn extrude(&mut self, x: f64, y: f64, f: f64) {
        let d = ((x - self.at[0]).powi(2) + (y - self.at[1]).powi(2)).sqrt();
        self.e += d * 0.0333; // 0.4 x 0.2 mm line of 1.75 mm filament
        let _ = writeln!(self.out, "G1 X{x:.3} Y{y:.3} E{:.5} F{f:.0}", self.e);
        self.at = [x, y];
    }
    fn circle(&mut self, c: [f64; 2], r: f64, chord: f64, f: f64, z: f64) {
        let n = ((2.0 * std::f64::consts::PI * r) / chord).ceil() as usize;
        self.travel(c[0] + r, c[1], z);
        for i in 1..=n {
            let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
            self.extrude(c[0] + r * a.cos(), c[1] + r * a.sin(), f);
        }
    }
}

fn main() {
    let mut g = G {
        out: String::new(),
        e: 0.0,
        at: [0.0, 0.0],
    };
    for l in [
        "; Generated test print (kiseki-gcode example gen_test_print).",
        "; Run: kiseki-cli --config printers/ender3-skr-mini.kdl --sim gcode printers/test-print.gcode",
        ";FLAVOR:Marlin",
        // No heating or fan commands: thermal support is another branch;
        // under the default unknown-command policy they would stop the job.
        "M73 P0 R4",
        "M117 Test print",
        "G21",
        "G90",
        "M82",
        "G28",
        "G92 E0",
    ] {
        g.line(l);
    }
    let c = [110.0, 110.0];
    for layer in 0..8 {
        let z = 0.2 + 0.2 * f64::from(layer);
        let _ = writeln!(g.out, ";LAYER:{layer}");
        let _ = writeln!(g.out, "G0 Z{z:.3} F6000");
        let _ = writeln!(g.out, "M73 P{}", layer * 12);
        // Perimeters: outer and inner, 0.1 mm chords.
        g.circle(c, 20.0, 0.1, 2400.0, z);
        g.circle(c, 19.6, 0.1, 3600.0, z);
        // A small boss with 0.05 mm chords (slicer arcs at speed).
        g.circle([c[0] + 30.0, c[1]], 2.0, 0.05, 3600.0, z);
        // A square island with 0.5 mm-rounded corners.
        let (x0, y0, s) = (c[0] - 45.0, c[1] - 10.0, 20.0);
        g.travel(x0 + 0.5, y0, z);
        for (a, b, cx, cy, a0) in [
            (x0 + s - 0.5, y0, x0 + s - 0.5, y0 + 0.5, -90.0f64),
            (x0 + s, y0 + s - 0.5, x0 + s - 0.5, y0 + s - 0.5, 0.0),
            (x0 + 0.5, y0 + s, x0 + 0.5, y0 + s - 0.5, 90.0),
            (x0, y0 + 0.5, x0 + 0.5, y0 + 0.5, 180.0),
        ] {
            g.extrude(a, b, 2400.0);
            for k in 1..=6 {
                let t = (a0 + 15.0 * f64::from(k)).to_radians();
                g.extrude(cx + 0.5 * t.cos(), cy + 0.5 * t.sin(), 2400.0);
            }
        }
        // Zig-zag infill inside the big circle, alternating direction.
        g.travel(c[0] - 13.0, c[1] - 13.0, z);
        let mut y = c[1] - 13.0;
        let mut right = true;
        while y < c[1] + 13.0 {
            let x = if right { c[0] + 13.0 } else { c[0] - 13.0 };
            g.extrude(x, y, 7200.0);
            y += 0.45;
            g.extrude(x, y, 7200.0);
            right = !right;
        }
    }
    g.line("G1 E-1 F2400");
    g.line("G0 Z10 F600");
    g.line("M73 P100");
    g.line("M84");
    print!("{}", g.out);
}
