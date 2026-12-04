// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A generated slicer-like test print (the `gen_test_print` example writes
//! `configs/printers/test-print.gcode` with it; tests generate smaller ones).
//!
//! Per layer: two perimeters of a circle with fine chords, a small boss
//! with finer chords (slicer "arcs"), a rounded square island, zig-zag
//! infill, retractions and z-hop travel between them. Heated (the
//! default): a slicer start sequence (bed and hotend set without waiting,
//! homing while heating, M190/M109 waits), part-fan changes at layer
//! starts and a cool-down at the end.

use std::fmt::Write as _;

/// What to generate.
#[derive(Debug, Clone, PartialEq)]
pub struct TestPrint {
    /// Layers (0.2 mm each from Z 0.2).
    pub layers: u32,
    /// Centre of the circles, mm.
    pub centre: [f64; 2],
    /// Radius of the outer perimeter, mm.
    pub radius: f64,
    /// Perimeter chord length, mm.
    pub chord: f64,
    /// Heating and fan commands (`None`: motion and extrusion only, for a
    /// printer without heaters or `allow-cold-extrusion`).
    pub heat: Option<Heat>,
}

/// Temperatures of a heated test print.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heat {
    /// Bed, °C.
    pub bed: f64,
    /// Hotend, °C.
    pub hotend: f64,
}

impl Default for TestPrint {
    /// The file in `configs/printers/`: 8 layers of a 20 mm circle with 0.1 mm
    /// chords, bed 60 °C, hotend 205 °C.
    fn default() -> Self {
        Self {
            layers: 8,
            centre: [110.0, 110.0],
            radius: 20.0,
            chord: 0.1,
            heat: Some(Heat {
                bed: 60.0,
                hotend: 205.0,
            }),
        }
    }
}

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

/// The G-code text of `p`.
pub fn generate(p: &TestPrint) -> String {
    let mut g = G {
        out: String::new(),
        e: 0.0,
        at: [0.0, 0.0],
    };
    g.line("; Generated test print (kiseki-gcode example gen_test_print).");
    g.line(
        "; Run: kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim run configs/printers/test-print.gcode",
    );
    g.line(";FLAVOR:Marlin");
    g.line("M73 P0 R4");
    g.line("M117 Test print");
    g.line("G21");
    g.line("G90");
    g.line("M82");
    if let Some(h) = p.heat {
        // Slicer start: targets without waiting, home while heating,
        // then wait (the hotend preheated below its printing temperature).
        let _ = writeln!(g.out, "M140 S{:.0}", h.bed);
        let _ = writeln!(g.out, "M104 S{:.0}", (h.hotend - 50.0).max(0.0));
        g.line("G28");
        let _ = writeln!(g.out, "M190 S{:.0}", h.bed);
        let _ = writeln!(g.out, "M109 S{:.0}", h.hotend);
        g.line("M105");
        g.line("M107");
    } else {
        g.line("G28");
    }
    g.line("G92 E0");
    let c = p.centre;
    let r = p.radius;
    for layer in 0..p.layers {
        let z = 0.2 + 0.2 * f64::from(layer);
        let _ = writeln!(g.out, ";LAYER:{layer}");
        let _ = writeln!(g.out, "G0 Z{z:.3} F6000");
        let _ = writeln!(g.out, "M73 P{}", layer * 100 / p.layers.max(1));
        if p.heat.is_some() {
            // Part fan: off on the first layer, half on the second, full
            // from the third (queued at this point of the print).
            match layer {
                0 => {}
                1 => g.line("M106 S128"),
                2 => g.line("M106 S255"),
                _ => {}
            }
        }
        // Perimeters: outer and inner.
        g.circle(c, r, p.chord, 2400.0, z);
        g.circle(c, r - 0.4, p.chord, 3600.0, z);
        // A small boss with half the chord (slicer arcs at speed).
        g.circle([c[0] + 1.5 * r, c[1]], 0.1 * r, p.chord / 2.0, 3600.0, z);
        // A square island with 0.5 mm-rounded corners.
        let s = r;
        let (x0, y0) = (c[0] - 2.25 * r, c[1] - 0.5 * r);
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
        let h = 0.65 * r;
        g.travel(c[0] - h, c[1] - h, z);
        let mut y = c[1] - h;
        let mut right = true;
        while y < c[1] + h {
            let x = if right { c[0] + h } else { c[0] - h };
            g.extrude(x, y, 7200.0);
            y += 0.45;
            g.extrude(x, y, 7200.0);
            right = !right;
        }
    }
    g.line("G1 E-1 F2400");
    g.line("G0 Z10 F600");
    if p.heat.is_some() {
        // Cool-down (queued: after the last move).
        g.line("M107");
        g.line("M104 S0");
        g.line("M140 S0");
    }
    g.line("M73 P100");
    g.line("M400");
    g.line("M105");
    g.line("M84");
    g.out
}
