// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The X/Y extents of a print, found by reading the job file before its
//! first line runs (bean ksk-213c), so that `BED_MESH_CALIBRATE
//! ADAPTIVE=1` in the file's start G-code can measure only the area the
//! print uses (`docs/host-architecture.md`, "Bed mesh").
//!
//! The extents are the bounding box of every extruding move of the file:
//! a G0/G1 with X or Y and a net-positive E, and a G2/G3 arc with a
//! net-positive E, bounded by its chords exactly as the job will cut it
//! ([`crate::arc::plan`], within [`crate::arc::CHORD_TOLERANCE`] of the
//! true arc), not by its end points. The modal state is followed as the
//! interpreter follows it: G90/G91 (G91 makes E relative too), M82/M83,
//! G92 (X, Y and E) and G28 (X and Y unknown after homing until the next
//! absolute move). Travel moves, retractions (E going back), moves with E
//! but no X/Y word (an unretract, a blob at one point) and moves from or
//! to an unknown position are not counted (a move to a known point from an
//! unknown one counts its end). Purge lines, skirts and brims extrude, so
//! they are part of the print. Not followed: lines inside macros the file
//! calls (a start macro's purge line), `SET_GCODE_OFFSET` (the live X/Y
//! offset is added when the mesh is measured), lines that do not parse.

use crate::objects::{self, ObjectBounds, ObjectCommand};
use crate::{Command, arc, parse_line};
use kiseki_machine::MeshArea;

/// What a job knows of its print's X/Y extents (machine X/Y, without the
/// live G-code offset).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PrintArea {
    /// Not in a print job (console, `exec`).
    #[default]
    NoJob,
    /// A job whose file was not read ahead (a stream, a macro job).
    NotScanned,
    /// The file has no extruding move.
    NoExtrusion,
    /// The scan lost the frame: an extruding move came after a `G92 X`
    /// or `G92 Y` set on an X/Y position it does not know (after `G28`
    /// the home position is the machine's, not the file's). A partial
    /// area would be wrong, so none is given.
    Incomplete,
    /// The bounding box of the extruding moves.
    Area(MeshArea),
}

/// The scan over a file's lines ([`ExtentsScan::line`], then
/// [`ExtentsScan::finish`]).
#[derive(Debug, Clone)]
pub struct ExtentsScan {
    absolute: bool,
    relative_e: bool,
    e: f64,
    /// Logical X/Y/Z (`None`: unknown).
    pos: [Option<f64>; 3],
    /// The G92 offset per axis (machine = logical + offset; `None`: set
    /// while the position was unknown).
    off: [Option<f64>; 3],
    lo: [f64; 2],
    hi: [f64; 2],
    any: bool,
    /// An extruding move could not be placed (see [`PrintArea::Incomplete`]).
    lost: bool,
    /// The labelled objects of the file (its `EXCLUDE_OBJECT_DEFINE` and
    /// `_START` markers), in file order. X/Y bounds come from the labels
    /// only (centre and outline); Z from the extruding moves between the
    /// object's markers.
    objects: Vec<ObjectBounds>,
    /// The object whose START marker was last read.
    current: Option<usize>,
}

impl Default for ExtentsScan {
    fn default() -> Self {
        Self {
            absolute: true,
            relative_e: false,
            e: 0.0,
            pos: [None; 3],
            off: [Some(0.0); 3],
            lo: [f64::INFINITY; 2],
            hi: [f64::NEG_INFINITY; 2],
            any: false,
            lost: false,
            objects: Vec::new(),
            current: None,
        }
    }
}

impl ExtentsScan {
    /// Read one line of the file.
    pub fn line(&mut self, line: &str) {
        // Only G and M lines (with or without a line number), and the
        // `EXCLUDE_OBJECT*` markers (`E`) matter; skip the rest without
        // parsing. Leading `(...)` comments come first (the interpreter's
        // lexer drops them before the word).
        let mut rest = line.trim_start();
        while let Some(r) = rest.strip_prefix('(') {
            match r.find(')') {
                Some(i) => rest = r[i + 1..].trim_start(),
                None => return,
            }
        }
        match rest.as_bytes().first() {
            Some(b'G' | b'g' | b'M' | b'm' | b'N' | b'n' | b'E' | b'e') => {}
            _ => return,
        }
        if let Ok(Some(c)) = parse_line(line) {
            self.command(&c);
        }
    }

    /// The extents found.
    pub fn finish(&self) -> PrintArea {
        if self.lost {
            PrintArea::Incomplete
        } else if self.any {
            PrintArea::Area(((self.lo[0], self.lo[1]), (self.hi[0], self.hi[1])))
        } else {
            PrintArea::NoExtrusion
        }
    }

    fn machine(&self, i: usize) -> Option<f64> {
        Some(self.pos[i]? + self.off[i]?)
    }

    /// An extruding move whose logical X/Y are known but whose G92 offset
    /// is not cannot be placed: the scan is then incomplete.
    fn note_unplaced(&mut self, extruding: bool) {
        let xy = || {
            self.pos.iter().take(2).all(Option::is_some)
                && self.off.iter().take(2).any(Option::is_none)
        };
        if extruding && xy() {
            self.lost = true;
        }
    }

    fn include(&mut self, p: [f64; 2]) {
        if p.iter().all(|v| v.is_finite()) {
            for (i, v) in p.iter().enumerate() {
                self.lo[i] = self.lo[i].min(*v);
                self.hi[i] = self.hi[i].max(*v);
            }
            self.any = true;
        }
    }

    /// The labelled objects found, in file order.
    pub fn objects(&self) -> &[ObjectBounds] {
        &self.objects
    }

    /// The object named `name`, added if new (`None`: more than
    /// [`objects::MAX_OBJECTS`]; later ones are not tracked).
    fn object(&mut self, name: &str) -> Option<usize> {
        if let Some(i) = self.objects.iter().position(|o| o.name == name) {
            return Some(i);
        }
        if self.objects.len() >= objects::MAX_OBJECTS {
            return None;
        }
        self.objects.push(ObjectBounds::new(name));
        Some(self.objects.len() - 1)
    }

    /// One point of the current object (if any).
    fn object_point(&mut self, p: [f64; 3]) {
        if let Some(i) = self.current {
            self.objects[i].include(p);
        }
    }

    /// The Z of an optional logical pose, for the current object: X/Y
    /// bounds come from the labels only.
    fn object_z(&mut self, p: [Option<f64>; 3]) {
        self.object_point([f64::NAN, f64::NAN, p[2].unwrap_or(f64::NAN)]);
    }

    fn object_command(&mut self, c: &ObjectCommand) {
        match c {
            ObjectCommand::Define {
                name,
                center,
                polygon,
                ..
            } => {
                if let Some(i) = self.object(name) {
                    if let Some([x, y]) = *center {
                        self.objects[i].include([x, y, f64::NAN]);
                    }
                    for p in polygon.iter().flatten() {
                        self.objects[i].include([p[0], p[1], f64::NAN]);
                    }
                }
            }
            ObjectCommand::Start { name, .. } => self.current = self.object(name),
            ObjectCommand::End { .. } => self.current = None,
            _ => {}
        }
    }

    /// The E delta of a line's E word, and E advanced by it.
    fn e_delta(&mut self, e: Option<f64>) -> Option<f64> {
        let rel = self.relative_e || !self.absolute;
        let d = e.map(|v| if rel { v } else { v - self.e });
        if let Some(d) = d {
            self.e += d;
        }
        d
    }

    fn command(&mut self, c: &Command) {
        match c {
            Command::Move { xyz, e, .. } => {
                let start = self.pos;
                let start_xy = [self.machine(0), self.machine(1)];
                for (i, w) in xyz.iter().take(3).enumerate() {
                    if let Some(v) = w {
                        self.pos[i] = if self.absolute {
                            Some(*v)
                        } else {
                            self.pos[i].map(|p| p + v)
                        };
                    }
                }
                let d = self.e_delta(*e);
                let xy = xyz[0].is_some() || xyz[1].is_some();
                let extruding = d.is_some_and(|d| d > 0.0);
                self.note_unplaced(xy && extruding);
                if extruding {
                    self.object_z(start);
                    self.object_z(self.pos);
                }
                if xy
                    && extruding
                    && let (Some(x), Some(y)) = (self.machine(0), self.machine(1))
                {
                    self.include([x, y]);
                    if let [Some(sx), Some(sy)] = start_xy {
                        self.include([sx, sy]);
                    }
                }
            }
            Command::Arc {
                xyz,
                e,
                centre,
                clockwise,
                ..
            } => {
                let start = self.pos;
                let end: [Option<f64>; 3] = std::array::from_fn(|i| match xyz[i] {
                    Some(v) if self.absolute => Some(v),
                    Some(v) => start[i].map(|p| p + v),
                    None => start[i],
                });
                let d = self.e_delta(*e);
                self.pos = end;
                let extruding = d.is_some_and(|d| d > 0.0);
                self.note_unplaced(extruding);
                if extruding {
                    // Z changes linearly along a helix: its ends bound it.
                    self.object_z(start);
                    self.object_z(end);
                }
                let ([Some(sx), Some(sy), _], [Some(ex), Some(ey), _]) = (start, end) else {
                    return;
                };
                let (Some(ox), Some(oy)) = (self.off[0], self.off[1]) else {
                    return;
                };
                if !extruding {
                    return;
                }
                // A malformed arc is refused when the job reaches it.
                if let Ok(ch) = arc::plan([sx, sy], [ex, ey], *centre, *clockwise) {
                    self.include([sx + ox, sy + oy]);
                    for p in &ch.points {
                        self.include([p[0] + ox, p[1] + oy]);
                    }
                }
            }
            Command::Home(axes) => {
                // As the interpreter: homing resets every G92 offset, also
                // of axes it does not home (`G28 Z`); only the homed
                // positions become unknown.
                self.off = [Some(0.0); 3];
                for (i, a) in [
                    kiseki_config::Axis::X,
                    kiseki_config::Axis::Y,
                    kiseki_config::Axis::Z,
                ]
                .iter()
                .enumerate()
                {
                    if axes.is_empty() || axes.contains(a) {
                        self.pos[i] = None;
                    }
                }
            }
            Command::SetPosition { xyz, e } => {
                for (i, w) in xyz.iter().take(3).enumerate() {
                    if let Some(v) = w {
                        self.off[i] = self.machine(i).map(|m| m - v);
                        self.pos[i] = Some(*v);
                    }
                }
                if let Some(v) = e {
                    self.e = *v;
                }
            }
            Command::Object(o) => self.object_command(o),
            Command::Absolute => self.absolute = true,
            Command::Relative => self.absolute = false,
            Command::AbsoluteE => self.relative_e = false,
            Command::RelativeE => self.relative_e = true,
            _ => {}
        }
    }
}

/// The extents of G-code text.
pub fn scan_text(text: &str) -> PrintArea {
    scan_text_objects(text).0
}

/// The print extents of G-code text and its labelled objects' bounds.
pub fn scan_text_objects(text: &str) -> (PrintArea, Vec<ObjectBounds>) {
    let mut s = ExtentsScan::default();
    for l in text.lines() {
        s.line(l);
    }
    (s.finish(), s.objects().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(text: &str) -> MeshArea {
        match scan_text(text) {
            PrintArea::Area(a) => a,
            other => panic!("{other:?}"),
        }
    }

    fn close(a: MeshArea, b: MeshArea, tol: f64) -> bool {
        (a.0.0 - b.0.0).abs() <= tol
            && (a.0.1 - b.0.1).abs() <= tol
            && (a.1.0 - b.1.0).abs() <= tol
            && (a.1.1 - b.1.1).abs() <= tol
    }

    #[test]
    fn absolute_moves_travel_and_retracts() {
        let a = area(
            "G28\nG90\nM82\nG1 Z0.3 F600\nG0 X5 Y5\n; travel only so far\n\
             G1 X50 Y60 E1\nG1 X80 Y60 E2\nG1 E1.2 ; retract\nG0 X200 Y200\n\
             G1 E2 ; unretract, no XY\nG1 X210 Y200 E1.9 ; E back: not counted\n",
        );
        assert_eq!(a, ((5.0, 5.0), (80.0, 60.0)));
    }

    #[test]
    fn relative_e_and_relative_xy() {
        // M83: each E is a delta. G91: X/Y and E relative.
        let a = area(
            "G28\nM83\nG1 X10 Y10\nG1 X20 Y10 E0.5\nG1 X25 E-1\nG91\nG1 X5 Y5 E0.5\nG1 X100 E-0.2\n",
        );
        assert_eq!(a, ((10.0, 10.0), (30.0, 15.0)));
        // G90 E absolute after G91 relative.
        let a = area("G28\nG91\nG1 X1\nG90\nG1 X10 Y10\nG1 X20 Y30 E1\n");
        assert_eq!(a, ((10.0, 10.0), (20.0, 30.0)));
        // Relative from an unknown position stays unknown.
        assert_eq!(
            scan_text("G28\nG91\nG1 X10 Y10 E1\n"),
            PrintArea::NoExtrusion
        );
    }

    #[test]
    fn g92_shifts_the_frame_and_resets_e() {
        // X10 is machine 10; G92 X0 there: logical 0 is machine 10.
        let a = area("G28\nG1 X10 Y10\nG92 X0 Y0 E0\nG1 X5 Y5 E1\nG92 E0\nG1 X6 Y5 E0.5\n");
        assert_eq!(a, ((10.0, 10.0), (16.0, 15.0)));
        // G28 resets the G92 offset.
        let a = area("G1 X10 Y10\nG92 X0 Y0\nG28\nG1 X1 Y1\nG1 X2 Y2 E1\n");
        assert_eq!(a, ((1.0, 1.0), (2.0, 2.0)));
    }

    #[test]
    fn g28_z_resets_every_g92_offset_like_the_interpreter() {
        // The interpreter clears X/Y/Z offsets on any G28, `G28 Z` too.
        let a = area("G28\nG90\nG1 X100 Y100\nG92 X0 Y0\nG28 Z\nG1 X10 Y10\nG1 X20 Y20 E1\n");
        assert_eq!(a, ((10.0, 10.0), (20.0, 20.0)));
    }

    #[test]
    fn g92_on_an_unknown_position_is_incomplete_not_partial() {
        // After G28 the file does not know X/Y; the shifted frame cannot be
        // placed: no area at all (the whole region is measured, and says why).
        assert_eq!(
            scan_text("G28\nG92 X0 Y0\nG1 X10 Y10 E1\nG1 X50 Y50 E2\n"),
            PrintArea::Incomplete
        );
        // Also when extruding moves came before it.
        assert_eq!(
            scan_text("G28\nG1 X5 Y5\nG1 X6 Y6 E1\nG28\nG92 X0 Y0\nG1 X10 Y10 E2\n"),
            PrintArea::Incomplete
        );
        // A G92 that moves nothing afterwards does not matter.
        assert_eq!(scan_text("G28\nG92 X0 Y0\nG1 E5\n"), PrintArea::NoExtrusion);
        // A later G28 restores the frame.
        let a = area("G28\nG92 X0 Y0\nG28\nG1 X10 Y10\nG1 X20 Y20 E1\n");
        assert_eq!(a, ((10.0, 10.0), (20.0, 20.0)));
    }

    #[test]
    fn leading_parenthesis_comments_are_dropped_like_the_interpreter() {
        let a = area(
            "G28\nG1 X10 Y10\n(obj 1) G1 X200 Y200 E1\n(a)(b) N5 G1 X210 Y210 E2\n(open G1 X300 Y300 E9\n",
        );
        assert_eq!(a, ((10.0, 10.0), (210.0, 210.0)));
    }

    #[test]
    fn arcs_are_bounded_by_their_chords_not_their_ends() {
        // A half circle from (100, 50) to (100, 150) around (100, 100),
        // counter-clockwise: through X150 (right).
        let a = area("G28\nG1 X100 Y50\nG3 X100 Y150 I0 J50 E5\n");
        assert!(
            close(a, ((100.0, 50.0), (150.0, 150.0)), arc::CHORD_TOLERANCE),
            "{a:?}"
        );
        // The same clockwise: through X50 (left).
        let a = area("G28\nG1 X100 Y50\nG2 X100 Y150 I0 J50 E5\n");
        assert!(
            close(a, ((50.0, 50.0), (100.0, 150.0)), arc::CHORD_TOLERANCE),
            "{a:?}"
        );
        // A full circle (I/J, end on start) and an R arc.
        let a = area("G28\nG1 X120 Y100\nG2 X120 Y100 I-20 J0 E5\n");
        assert!(
            close(a, ((80.0, 80.0), (120.0, 120.0)), arc::CHORD_TOLERANCE),
            "{a:?}"
        );
        let a = area("G28\nG1 X0 Y0\nG2 X20 Y0 R10 E1\n");
        assert!(
            close(a, ((0.0, 0.0), (20.0, 10.0)), arc::CHORD_TOLERANCE),
            "{a:?}"
        );
        // Relative arc (G91), and an arc without E: travel.
        let a = area("G28\nG1 X100 Y100\nG91\nG3 X0 Y20 I0 J10 E1\n");
        assert!(
            close(a, ((100.0, 100.0), (110.0, 120.0)), arc::CHORD_TOLERANCE),
            "{a:?}"
        );
        assert_eq!(
            scan_text("G28\nG1 X100 Y100\nG3 X0 Y20 I0 J10\n"),
            PrintArea::NoExtrusion
        );
        // A malformed arc is not counted.
        assert_eq!(
            scan_text("G28\nG1 X0 Y0\nG2 X50 Y0 R1 E1\n"),
            PrintArea::NoExtrusion
        );
    }

    #[test]
    fn nothing_extruded() {
        assert_eq!(scan_text(""), PrintArea::NoExtrusion);
        assert_eq!(
            scan_text("G28\nG1 X10 Y10 F3000\nG1 E5 ; prime in place\nM104 S200\n"),
            PrintArea::NoExtrusion
        );
        // Lines that do not parse are skipped, comments and other
        // commands ignored.
        let a = area(
            "G28\nG1 X1 Y1\n; G1 X300 Y300 E9\nG1 Q5\nSET_FAN_SPEED FAN=x SPEED=1\nG1 X2 Y3 E1 ; done\n",
        );
        assert_eq!(a, ((1.0, 1.0), (2.0, 3.0)));
    }

    #[test]
    fn objects_come_from_labels_and_extruding_moves() {
        // X/Y from the labels, Z from the extruding moves.
        let (_, o) = scan_text_objects(
            "EXCLUDE_OBJECT_DEFINE NAME=a CENTER=1,2 POLYGON=[[0,0],[4,0],[4,6],[0,6]]\n\
             EXCLUDE_OBJECT_DEFINE NAME=b POLYGON=[[10,10],[12,10],[12,12]]\n\
             G28\nG90\nM82\n\
             G1 X1 Y1 Z0.2\n\
             EXCLUDE_OBJECT_START NAME=a\n\
             G1 X2 Y3 Z0.2 E1\n\
             G1 X3 Y4 Z5 E2\n\
             EXCLUDE_OBJECT_END\n\
             EXCLUDE_OBJECT_START NAME=b\n\
             G1 X10.5 Y10.5 Z0.4\n\
             G1 X11 Y11 Z0.4 E3\n\
             EXCLUDE_OBJECT_END\n\
             G1 X30 Y30 E4\n",
        );
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].name, "a");
        // The outline and centre bound X/Y; the extruding moves Z.
        assert_eq!(
            (o[0].lo, o[0].hi),
            (
                [Some(0.0), Some(0.0), Some(0.2)],
                [Some(4.0), Some(6.0), Some(5.0)]
            )
        );
        // The last move is outside any object: it does not count.
        assert_eq!(
            (o[1].lo, o[1].hi),
            (
                [Some(10.0), Some(10.0), Some(0.4)],
                [Some(12.0), Some(12.0), Some(0.4)]
            )
        );
    }

    #[test]
    fn extruding_moves_give_z_only_never_x_or_y() {
        // A move outside the outline does not widen X/Y; an arc inside an
        // object adds only its Z ends.
        let (_, o) = scan_text_objects(
            "EXCLUDE_OBJECT_DEFINE NAME=a POLYGON=[[0,0],[4,0],[4,4]]\n\
             G28\nG90\nM82\nG1 X1 Y1 Z0.2\n\
             EXCLUDE_OBJECT_START NAME=a\n\
             G1 X100 Y100 Z0.3 E1\n\
             G3 X100 Y150 Z0.5 I0 J25 E5\n\
             EXCLUDE_OBJECT_END\n",
        );
        assert_eq!(
            (o[0].lo, o[0].hi),
            (
                [Some(0.0), Some(0.0), Some(0.2)],
                [Some(4.0), Some(4.0), Some(0.5)]
            )
        );
        // START/END without DEFINE: no X/Y bound at all.
        let (_, o) = scan_text_objects(
            "G28\nG90\nM82\nG1 Z0.2\nEXCLUDE_OBJECT_START NAME=a\nG1 X5 Y5 Z0.4 E1\nEXCLUDE_OBJECT_END\n",
        );
        assert_eq!(o[0].lo, [None, None, Some(0.2)]);
        assert_eq!(o[0].hi, [None, None, Some(0.4)]);
        // A centre without an outline is a point bound.
        let (_, o) = scan_text_objects("EXCLUDE_OBJECT_DEFINE NAME=c CENTER=7,8\n");
        assert_eq!(
            (o[0].lo, o[0].hi),
            ([Some(7.0), Some(8.0), None], [Some(7.0), Some(8.0), None])
        );
    }

    #[test]
    fn g91_and_g92_z_inside_an_object() {
        let (_, o) = scan_text_objects(
            "G28\nG90\nM82\nG1 X1 Y1 Z1\nEXCLUDE_OBJECT_START NAME=a\n\
             G91\nG1 Z0.5 E1\nG90\nG92 Z10\nG1 Z12 E2\nEXCLUDE_OBJECT_END\n",
        );
        // Logical Z: 1 -> 1.5 (relative), then G92 sets 10, move to 12.
        assert_eq!(o[0].lo[2], Some(1.0));
        assert_eq!(o[0].hi[2], Some(12.0));
    }

    #[test]
    fn objects_beyond_the_cap_are_not_counted() {
        let mut t = String::new();
        for i in 0..objects::MAX_OBJECTS + 5 {
            t.push_str(&format!("EXCLUDE_OBJECT_DEFINE NAME=o{i} CENTER=1,1\n"));
        }
        let (_, o) = scan_text_objects(&t);
        assert_eq!(o.len(), objects::MAX_OBJECTS);
    }

    /// A large file (half a million lines) scans in one pass; no time is
    /// asserted, this only has to finish with the right box.
    #[test]
    fn large_file() {
        use std::fmt::Write as _;
        let mut t = String::from("G28\nG90\nM83\nG1 Z0.2\n");
        for k in 0..500_000u32 {
            let x = 20.0 + f64::from(k % 1000) * 0.15;
            let y = 30.0 + f64::from(k / 1000) * 0.2;
            let _ = writeln!(t, "G1 X{x:.3} Y{y:.3} E0.0123");
        }
        let a = area(&t);
        assert!(close(a, ((20.0, 30.0), (169.85, 129.8)), 1e-9), "{a:?}");
    }
}
