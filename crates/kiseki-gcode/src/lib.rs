// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A thin G-code layer over [`kiseki_machine::Machine`].
//!
//! Layering (`docs/extensions-and-api.md`): G-code is one front end of the
//! core API. Every command here maps to one machine method; this crate
//! only parses words and keeps the modal state (absolute/relative, feed
//! rate). No macros, no extrusion.
//!
//! | G-code | meaning | machine call |
//! |---|---|---|
//! | `G0`/`G1 [X] [Y] [Z] [F]` | straight move (G0 = G1; F in mm/min, modal) | `move_to` |
//! | `G4 P<ms>` / `G4 S<s>` | dwell | sleep on the machine's clock |
//! | `G28 [X] [Y] [Z]` | home the named axes (none: all) | `home` |
//! | `G90` / `G91` | absolute / relative XYZ | modal state |
//! | `M17` | enable motors | `enable` |
//! | `M18`, `M84` | release motors (homing is lost) | `disable` |
//! | `M114` | report position | `position` |
//! | `M999` | recover from a fault | `recover` |
//! | `M104 S<°C> [T0]` | tool heater target (no wait) | `set_temperature` |
//! | `M109 S<°C>` / `M109 R<°C>` | set and wait: `S` waits only when heating, `R` heating or cooling | `set_temperature`, `wait_temperature` |
//! | `M140 S<°C>` / `M190 S|R<°C>` | bed, as M104 / M109 | same |
//! | `M105` | report temperatures (`T:<now> /<target> B:<now> /<target>`) | `temperatures` |
//! | `M106 [S<0..255>] [P<n>]` / `M107 [P<n>]` | fan duty / off; `P` = n-th fan without a heater link, default the fan named `part` | `set_fan` |
//!
//! The tool heater is the one named `hotend` (else `extruder`, else the
//! first with `min-extrude-temp`), the bed the one named `bed`. Heater
//! commands work before motors are enabled (cold machine).
//!
//! Comments (`;` to end of line, `( ... )`), line numbers (`N12`) and a
//! trailing checksum (`*71`, not verified) are accepted. Every other word
//! or command is an error naming the line.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

#[cfg(feature = "sim")]
pub mod sim;

use kiseki_config::Axis;
use kiseki_machine::{Machine, MachineError};
use std::io::BufRead;
use std::time::Duration;

/// Longest G4 dwell accepted, seconds (one hour).
pub const MAX_DWELL_S: f64 = 3600.0;

/// One parsed command.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// G0/G1.
    Move {
        /// X, Y, Z words.
        xyz: [Option<f64>; 3],
        /// F word, mm/min.
        feed: Option<f64>,
    },
    /// G4.
    Dwell(Duration),
    /// G28 with the named axes (empty: all).
    Home(Vec<Axis>),
    /// G90.
    Absolute,
    /// G91.
    Relative,
    /// M17.
    Enable,
    /// M18 / M84.
    Disable,
    /// M114.
    ReportPosition,
    /// M999.
    Recover,
    /// M104 / M109 / M140 / M190.
    SetTemp {
        /// Bed (M140/M190) rather than the tool heater.
        bed: bool,
        /// Target, °C.
        target: f64,
        /// Wait: `None` no, `Some(false)` only when heating (S), `Some(true)`
        /// either direction (R).
        wait: Option<bool>,
    },
    /// M105.
    ReportTemps,
    /// M106 / M107: fan (P index), duty 0..1.
    Fan {
        /// `P` word.
        index: Option<u8>,
        /// Duty.
        duty: f64,
    },
}

/// A G-code problem.
#[derive(Debug, thiserror::Error)]
pub enum GcodeError {
    /// The line does not parse.
    #[error("line {line}: {msg}")]
    Parse {
        /// 1-based line number.
        line: usize,
        /// What is wrong.
        msg: String,
    },
    /// The machine refused or failed.
    #[error("line {line}: {source}")]
    Machine {
        /// 1-based line number.
        line: usize,
        /// Error.
        source: MachineError,
    },
    /// Reading the input failed.
    #[error("read: {0}")]
    Io(#[from] std::io::Error),
}

fn strip(line: &str) -> String {
    let mut out = String::new();
    let mut paren = false;
    for c in line.chars() {
        match c {
            ';' if !paren => break,
            '(' => paren = true,
            ')' => paren = false,
            '*' if !paren => break,
            c if !paren => out.push(c),
            _ => {}
        }
    }
    out
}

/// Split into words (`G1`, `X10.5`); letters are case-insensitive, spaces
/// between words are optional.
fn words(s: &str) -> Result<Vec<(char, String)>, String> {
    let mut out: Vec<(char, String)> = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        if !c.is_ascii_alphabetic() {
            return Err(format!("unexpected `{c}`"));
        }
        let mut num = String::new();
        while let Some(&d) = chars.peek() {
            if d.is_ascii_digit() || d == '.' || d == '-' || d == '+' {
                num.push(d);
                chars.next();
            } else if d.is_whitespace() && num.is_empty() {
                chars.next();
            } else {
                break;
            }
        }
        out.push((c.to_ascii_uppercase(), num));
    }
    Ok(out)
}

fn num(letter: char, v: &str) -> Result<f64, String> {
    v.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .ok_or_else(|| format!("{letter} needs a number, found `{v}`"))
}

/// Parse one line; `Ok(None)` for an empty or comment-only line.
pub fn parse_line(line: &str) -> Result<Option<Command>, String> {
    let mut w = words(&strip(line))?;
    if w.first().is_some_and(|(c, _)| *c == 'N') {
        w.remove(0);
    }
    let Some((c, code)) = w.first().cloned() else {
        return Ok(None);
    };
    let rest = &w[1..];
    let cmd = format!("{c}{code}");
    let only = |allowed: &str| -> Result<(), String> {
        for (l, _) in rest {
            if !allowed.contains(*l) {
                let hint = if *l == 'E' {
                    " (extrusion is not supported yet)"
                } else {
                    ""
                };
                return Err(format!("{cmd}: unsupported word `{l}`{hint}"));
            }
        }
        Ok(())
    };
    let code_n = code
        .parse::<u32>()
        .map_err(|_| format!("unsupported command `{cmd}`"))?;
    let r = match (c, code_n) {
        ('G', 0 | 1) => {
            only("XYZF")?;
            let mut xyz = [None; 3];
            let mut feed = None;
            for (l, v) in rest {
                let v = num(*l, v)?;
                match l {
                    'X' => xyz[0] = Some(v),
                    'Y' => xyz[1] = Some(v),
                    'Z' => xyz[2] = Some(v),
                    _ => {
                        if v <= 0.0 {
                            return Err(format!("F must be positive, not {v}"));
                        }
                        feed = Some(v);
                    }
                }
            }
            Command::Move { xyz, feed }
        }
        ('G', 4) => {
            only("PS")?;
            let mut secs = 0.0f64;
            for (l, v) in rest {
                let v = num(*l, v)?;
                if v < 0.0 {
                    return Err("G4: negative dwell".into());
                }
                secs += if *l == 'P' { v / 1000.0 } else { v };
            }
            if secs > MAX_DWELL_S {
                return Err(format!(
                    "G4: dwell of {secs} s is longer than the {MAX_DWELL_S} s allowed"
                ));
            }
            Command::Dwell(Duration::try_from_secs_f64(secs).map_err(|e| format!("G4: {e}"))?)
        }
        ('G', 28) => {
            only("XYZ")?;
            Command::Home(
                rest.iter()
                    .filter_map(|(l, _)| Axis::parse(&l.to_string()))
                    .collect(),
            )
        }
        ('G', 90) => {
            only("")?;
            Command::Absolute
        }
        ('G', 91) => {
            only("")?;
            Command::Relative
        }
        ('M', 17) => {
            only("")?;
            Command::Enable
        }
        ('M', 18 | 84) => {
            only("")?;
            Command::Disable
        }
        ('M', 114) => {
            only("")?;
            Command::ReportPosition
        }
        ('M', 999) => {
            only("")?;
            Command::Recover
        }
        ('M', n @ (104 | 109 | 140 | 190)) => {
            let waits = n == 109 || n == 190;
            only(if waits { "SRT" } else { "ST" })?;
            let mut target = None;
            let mut any = false;
            for (l, v) in rest {
                let x = num(*l, v)?;
                match l {
                    'S' => target = Some(x),
                    'R' => {
                        target = Some(x);
                        any = true;
                    }
                    _ if x != 0.0 => return Err(format!("{cmd}: only tool T0 exists")),
                    _ => {}
                }
            }
            let target = target.ok_or_else(|| format!("{cmd}: needs S<°C>"))?;
            Command::SetTemp {
                bed: n >= 140,
                target,
                wait: waits.then_some(any),
            }
        }
        ('M', 105) => {
            only("T")?;
            Command::ReportTemps
        }
        ('M', n @ (106 | 107)) => {
            only(if n == 106 { "SP" } else { "P" })?;
            let mut index = None;
            let mut duty = if n == 106 { 1.0 } else { 0.0 };
            for (l, v) in rest {
                let x = num(*l, v)?;
                match l {
                    'S' if (0.0..=255.0).contains(&x) => duty = x / 255.0,
                    'S' => return Err(format!("{cmd}: S must be 0..255")),
                    _ if (0.0..=255.0).contains(&x) && x.fract() == 0.0 => index = Some(x as u8),
                    _ => return Err(format!("{cmd}: P must be a fan number")),
                }
            }
            Command::Fan { index, duty }
        }
        _ => return Err(format!("unsupported command `{cmd}`")),
    };
    Ok(Some(r))
}

/// Modal state and execution.
#[derive(Debug, Clone)]
pub struct Interpreter {
    /// G90 (true) or G91.
    pub absolute: bool,
    /// Feed rate, mm/min.
    pub feed: f64,
    /// Lines executed.
    pub lines: usize,
}

impl Default for Interpreter {
    /// Absolute, F3000 (50 mm/s).
    fn default() -> Self {
        Self {
            absolute: true,
            feed: 3000.0,
            lines: 0,
        }
    }
}

/// M105 reply text: `T:<now> /<target> B:<now> /<target>`, then every
/// other heater by name.
pub fn format_temps(m: &Machine) -> String {
    let tool = m.tool_heater();
    let bed = m.bed_heater();
    let mut parts = Vec::new();
    let mut rest = Vec::new();
    for h in m.temperatures() {
        let now = h.temp.map_or("--".to_string(), |t| format!("{t:.1}"));
        let s = format!("{now} /{:.1}", h.target);
        if Some(&h.name) == tool.as_ref() {
            parts.insert(0, format!("T:{s}"));
        } else if Some(&h.name) == bed.as_ref() {
            parts.push(format!("B:{s}"));
        } else {
            rest.push(format!("{}:{s}", h.name));
        }
    }
    parts.extend(rest);
    parts.join(" ")
}

/// `X:.. Y:.. Z:..` as M114 reports it.
pub fn format_position(m: &Machine) -> String {
    let p = m.position();
    let f = |v: Option<f64>| v.map_or("?".to_string(), |v| format!("{v:.4}"));
    let mut s = format!(
        "X:{} Y:{} Z:{}",
        f(p.toolhead[0]),
        f(p.toolhead[1]),
        f(p.toolhead[2])
    );
    if p.homed != [true; 3] {
        let un: String = Axis::ALL
            .iter()
            .filter(|a| !p.homed[a.index()])
            .map(|a| a.name().to_uppercase())
            .collect();
        s.push_str(&format!(" (not homed: {un})"));
    }
    s
}

impl Interpreter {
    /// Execute one command; returns text to print (M114).
    pub fn execute(&mut self, m: &Machine, c: Command) -> Result<Option<String>, MachineError> {
        match c {
            Command::Move { xyz, feed } => {
                if let Some(f) = feed {
                    self.feed = f;
                }
                let target = if self.absolute {
                    xyz
                } else {
                    let p = m.position().toolhead;
                    let mut t = [None; 3];
                    let mut unhomed = String::new();
                    for a in Axis::ALL {
                        let i = a.index();
                        if let Some(d) = xyz[i] {
                            match p[i] {
                                Some(c) => t[i] = Some(c + d),
                                None => unhomed.push_str(&a.name().to_uppercase()),
                            }
                        }
                    }
                    if !unhomed.is_empty() {
                        return Err(MachineError::NotHomed { axes: unhomed });
                    }
                    t
                };
                if target.iter().any(Option::is_some) {
                    m.move_to(target, self.feed / 60.0)?;
                }
            }
            Command::Dwell(d) => m.clock().sleep(d),
            Command::Home(axes) => {
                m.home(&axes)?;
            }
            Command::Absolute => self.absolute = true,
            Command::Relative => self.absolute = false,
            Command::Enable => m.enable()?,
            Command::Disable => m.disable()?,
            Command::ReportPosition => return Ok(Some(format_position(m))),
            Command::Recover => {
                m.recover()?;
            }
            Command::SetTemp { bed, target, wait } => {
                let name = if bed { m.bed_heater() } else { m.tool_heater() };
                let name = name.ok_or_else(|| {
                    MachineError::Refused(format!(
                        "no {} heater in the config (a heater named `{}`)",
                        if bed { "bed" } else { "tool" },
                        if bed { "bed" } else { "hotend" }
                    ))
                })?;
                m.set_temperature(&name, target)?;
                if let Some(any) = wait
                    && target > 0.0
                {
                    let now = m
                        .temperatures()
                        .into_iter()
                        .find(|h| h.name == name)
                        .and_then(|h| h.temp);
                    let w = kiseki_machine::TempWait::for_heater(bed);
                    if any || now.is_none_or(|t| t < target - w.tolerance) {
                        m.wait_temperature(&name, w)?;
                    }
                }
            }
            Command::ReportTemps => return Ok(Some(format_temps(m))),
            Command::Fan { index, duty } => {
                let cfg = m.config();
                let free: Vec<&str> = cfg
                    .fans
                    .iter()
                    .filter(|f| f.heater.is_none())
                    .map(|f| f.name.as_str())
                    .collect();
                let name = match index {
                    Some(i) => free.get(usize::from(i)).copied(),
                    None => free
                        .iter()
                        .copied()
                        .find(|n| *n == "part")
                        .or(free.first().copied()),
                };
                let name = name.ok_or_else(|| {
                    MachineError::Refused(format!(
                        "no such fan (fans without a heater link: {})",
                        free.join(", ")
                    ))
                })?;
                m.set_fan(name, duty)?;
            }
        }
        Ok(None)
    }

    /// Parse and execute one line (`line_no` for messages).
    pub fn run_line(
        &mut self,
        m: &Machine,
        line: &str,
        line_no: usize,
    ) -> Result<Option<String>, GcodeError> {
        let Some(c) = parse_line(line).map_err(|msg| GcodeError::Parse { line: line_no, msg })?
        else {
            return Ok(None);
        };
        self.lines += 1;
        self.execute(m, c).map_err(|source| GcodeError::Machine {
            line: line_no,
            source,
        })
    }

    /// Run every line of `input`, stopping at the first error; output of
    /// M114 goes to `out`.
    pub fn run(
        &mut self,
        m: &Machine,
        input: impl BufRead,
        mut out: impl FnMut(&str),
    ) -> Result<usize, GcodeError> {
        for (i, line) in input.lines().enumerate() {
            if let Some(s) = self.run_line(m, &line?, i + 1)? {
                out(&s);
            }
        }
        Ok(self.lines)
    }
}

/// What a G-code run took.
#[derive(Debug, Clone)]
pub struct RunStats {
    /// Lines read.
    pub lines: usize,
    /// Machine (simulated, for a virtual clock) time.
    pub simulated: Duration,
    /// Wall-clock time.
    pub wall: Duration,
    /// The first error, if the run stopped on one (its line is in it).
    pub error: Option<String>,
}

impl RunStats {
    /// Simulated time per wall-clock time.
    pub fn speedup(&self) -> f64 {
        self.simulated.as_secs_f64() / self.wall.as_secs_f64().max(1e-9)
    }
}

impl std::fmt::Display for RunStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} lines; machine time {:.3} s, wall {:.3} s ({:.1}x)",
            self.lines,
            self.simulated.as_secs_f64(),
            self.wall.as_secs_f64(),
            self.speedup()
        )?;
        if let Some(e) = &self.error {
            write!(f, "; stopped: {e}")?;
        }
        Ok(())
    }
}

impl Interpreter {
    /// [`Interpreter::run`], measuring the machine's time (virtual for a
    /// simulated printer) and the wall-clock time. An error ends the run
    /// and is reported in [`RunStats::error`].
    // The wall-clock time is measured, never waited on.
    #[allow(clippy::disallowed_methods)]
    pub fn run_timed(
        &mut self,
        m: &Machine,
        input: impl BufRead,
        out: impl FnMut(&str),
    ) -> RunStats {
        let (t0, w0) = (m.clock().now(), std::time::Instant::now());
        let r = self.run(m, input, out);
        RunStats {
            lines: self.lines,
            simulated: m.clock().elapsed(t0),
            wall: w0.elapsed(),
            error: r.err().map(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_subset() {
        assert_eq!(
            parse_line("G1 X10 Y-2.5 F6000 ; comment").unwrap(),
            Some(Command::Move {
                xyz: [Some(10.0), Some(-2.5), None],
                feed: Some(6000.0)
            })
        );
        assert_eq!(
            parse_line("n10 g0z5*33").unwrap(),
            Some(Command::Move {
                xyz: [None, None, Some(5.0)],
                feed: None
            })
        );
        assert_eq!(
            parse_line("G28 X Z").unwrap(),
            Some(Command::Home(vec![Axis::X, Axis::Z]))
        );
        assert_eq!(parse_line("G28").unwrap(), Some(Command::Home(vec![])));
        assert_eq!(
            parse_line("G4 P250").unwrap(),
            Some(Command::Dwell(Duration::from_millis(250)))
        );
        assert_eq!(parse_line("M84").unwrap(), Some(Command::Disable));
        assert_eq!(parse_line("M18").unwrap(), Some(Command::Disable));
        assert_eq!(parse_line("(only a comment)").unwrap(), None);
        assert_eq!(parse_line("   ").unwrap(), None);
        assert!(parse_line("G1 X1 E2").unwrap_err().contains("extrusion"));
        assert_eq!(
            parse_line("M104 S200").unwrap(),
            Some(Command::SetTemp {
                bed: false,
                target: 200.0,
                wait: None
            })
        );
        assert_eq!(
            parse_line("M190 R60").unwrap(),
            Some(Command::SetTemp {
                bed: true,
                target: 60.0,
                wait: Some(true)
            })
        );
        assert_eq!(
            parse_line("M106 S127.5").unwrap(),
            Some(Command::Fan {
                index: None,
                duty: 0.5
            })
        );
        assert!(parse_line("M104 S200 T1").unwrap_err().contains("T0"));
        assert!(parse_line("M106 S300").is_err());
        assert!(parse_line("M109").unwrap_err().contains("needs S"));
        assert!(
            parse_line("M82")
                .unwrap_err()
                .contains("unsupported command `M82`")
        );
        assert!(
            parse_line("G1 X1.2.3")
                .unwrap_err()
                .contains("X needs a number")
        );
        assert!(
            parse_line("G1 F0")
                .unwrap_err()
                .contains("F must be positive")
        );
        assert!(
            parse_line("G90 X1")
                .unwrap_err()
                .contains("unsupported word")
        );
    }

    #[test]
    fn hostile_lines_never_panic() {
        for l in [
            "G4 S99999999999999999999999",
            "G4 P1e30",
            "G4 S1e308 S1e308",
            "G4 P18446744073709551615999",
            "G4 S3600.0001",
            "G1 X1e400 F1",
            "G1 X-0 F0.0000000000000000000000000000000000000001",
            "G1 X.5.5",
            "G1 X+",
            "G28 X Y Z A",
            "N",
            "*",
            "(",
            "G1 X5 (unterminated",
            "G\u{e9}",
            "G\u{661}",
        ] {
            let _ = parse_line(l);
        }
        assert!(parse_line("G4 S3601").unwrap_err().contains("longer than"));
        assert!(parse_line("G4 P1e30").is_err());
        assert_eq!(
            parse_line("G4 S3600").unwrap(),
            Some(Command::Dwell(Duration::from_secs(3600)))
        );
        // Random lines over the G-code alphabet (xorshift, fixed seed).
        let alpha: Vec<char> = "GMXYZFPSNEgmxyzfpsn0123456789.-+ ;()*\t\u{0}e\u{e9}"
            .chars()
            .collect();
        let mut x = 88_172_645_463_325_252u64;
        let mut next = |m: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % m as u64) as usize
        };
        for _ in 0..20_000 {
            let n = next(30);
            let line: String = (0..n).map(|_| alpha[next(alpha.len())]).collect();
            let _ = parse_line(&line);
        }
    }
}
