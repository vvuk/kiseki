// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Offline numbers for `docs/motion-shaping-proposal.md`: how input
//! shaping (ZV and ZVD, Singer and Seering 1990) and pressure advance
//! change a trapezoid move, and what representing the result on the wire
//! costs (segments per second, error vs segment length).
//!
//! `cargo run --release -p kiseki-machine --example shaping_experiment`
#![allow(clippy::print_stdout, missing_docs)]

use kiseki_machine::lookahead::Trapezoid;

/// Position of a trapezoid at time t (0 before, length after).
fn x(tr: &Trapezoid, t: f64) -> f64 {
    if t <= 0.0 { 0.0 } else { tr.s_at(t) }
}

/// Impulses (amplitude, delay) of ZV and ZVD shapers for natural frequency
/// `f` Hz and damping `z` (Singer and Seering 1990).
fn shaper(kind: &str, f: f64, z: f64) -> Vec<(f64, f64)> {
    let wd = 2.0 * std::f64::consts::PI * f * (1.0 - z * z).sqrt();
    let k = (-z * std::f64::consts::PI / (1.0 - z * z).sqrt()).exp();
    let half = std::f64::consts::PI / wd;
    match kind {
        "ZV" => vec![(1.0 / (1.0 + k), 0.0), (k / (1.0 + k), half)],
        _ => {
            let d = (1.0 + k) * (1.0 + k);
            vec![(1.0 / d, 0.0), (2.0 * k / d, half), (k * k / d, 2.0 * half)]
        }
    }
}

/// Max |fit - truth| (µsteps) when `f` is represented by cubic Hermite
/// pieces of length `h` seconds (position and velocity matched at the
/// piece ends: what a sample-and-refit host stage would send), over
/// [0, t_end]; and the number of pieces.
fn hermite_error(f: &dyn Fn(f64) -> f64, t_end: f64, h: f64, spm: f64) -> (f64, usize) {
    let dv = |t: f64| (f(t + 1e-7) - f(t - 1e-7)) / 2e-7;
    let n = (t_end / h).ceil() as usize;
    let mut worst = 0.0f64;
    for i in 0..n {
        let (a, b) = (i as f64 * h, ((i + 1) as f64 * h).min(t_end));
        let (p0, p1, v0, v1) = (f(a), f(b), dv(a), dv(b));
        let l = b - a;
        for j in 1..20 {
            let u = j as f64 / 20.0;
            let h00 = 2.0 * u * u * u - 3.0 * u * u + 1.0;
            let h10 = u * u * u - 2.0 * u * u + u;
            let h01 = -2.0 * u * u * u + 3.0 * u * u;
            let h11 = u * u * u - u * u;
            let fit = h00 * p0 + h10 * l * v0 + h01 * p1 + h11 * l * v1;
            worst = worst.max((fit - f(a + u * l)).abs() * spm);
        }
    }
    (worst, n)
}

fn main() {
    // A 50 mm move at 150 mm/s, 3000 mm/s^2, then a 2 mm one: typical
    // infill line and a short perimeter piece. 80 µsteps/mm (GT2, 16 µsteps).
    let spm = 80.0;
    for (len, v, a) in [(50.0, 150.0, 3000.0), (2.0, 150.0, 3000.0)] {
        let tr = Trapezoid::new(len, 0.0, 0.0, v, a);
        let dur = tr.duration();
        println!("move {len} mm at {v} mm/s, {a} mm/s^2: {dur:.4} s, 3 phases");
        for kind in ["ZV", "ZVD"] {
            let imp = shaper(kind, 40.0, 0.1);
            let shift = imp.last().map_or(0.0, |i| i.1);
            let shaped = |t: f64| imp.iter().map(|(am, d)| am * x(&tr, t - d)).sum::<f64>();
            // Analytic: a sum of shifted piecewise quadratics is piecewise
            // quadratic with every phase boundary repeated per impulse.
            let breaks = 4 * imp.len() - 1;
            println!(
                "  {kind} 40 Hz zeta 0.1: +{:.1} ms, exact as {breaks} order-2 pieces ({:.0} per s of motion)",
                shift * 1e3,
                breaks as f64 / (dur + shift)
            );
            for h in [0.001, 0.002, 0.005, 0.010, 0.020] {
                let (err, n) = hermite_error(&shaped, dur + shift, h, spm);
                println!(
                    "    refit with cubic pieces of {:4.0} ms: {n:4} pieces ({:4.0}/s), max error {err:.3} µstep",
                    h * 1e3,
                    1.0 / h
                );
            }
        }
        // Pressure advance: e = r (s + K v), r = 0.0333 filament/mm,
        // K = 0.04 s; E at 400 µsteps/mm. Exact: piecewise quadratic (the
        // velocity steps by r K a at every phase boundary). Smoothed over a
        // window w (box): piecewise cubic, exact as order-3 pieces.
        let (r, kpa, espm, w) = (0.0333, 0.04, 400.0, 0.02);
        let e_pa =
            |t: f64| r * (x(&tr, t) + kpa * if t > 0.0 && t < dur { tr.v_at(t) } else { 0.0 });
        let box_pa = |t: f64| {
            let n = 40;
            (0..n)
                .map(|i| e_pa(t - w / 2.0 + w * (i as f64 + 0.5) / n as f64))
                .sum::<f64>()
                / n as f64
        };
        let jump = r * kpa * a * espm / 20_000.0;
        println!(
            "  pressure advance K {kpa} s: E speed steps by {:.1} mm/s ({jump:.2} µstep/tick at 20 kHz) at each of 4 phase boundaries; exact as 3 order-2 pieces",
            r * kpa * a
        );
        println!(
            "  pressure advance smoothed over {:.0} ms: exact as 7 order-3 pieces; refit:",
            w * 1e3
        );
        for h in [0.001, 0.005, 0.020] {
            let (err, n) = hermite_error(&box_pa, dur + w, h, espm);
            println!(
                "    cubic pieces of {:4.0} ms: {n:4} pieces, max error {err:.3} µstep",
                h * 1e3
            );
        }
    }
}
