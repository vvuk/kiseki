// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Load cells on the host (`docs/load-cell.md`): each config `load-cell`
//! is configured on its device at bring-up and again at every recover,
//! and [`crate::Machine::load_cell_read`] streams its raw readings for a
//! while and summarises them (G-code `LOAD_CELL_READ`).
//!
//! Homing and probing through a load cell: `crate::load_cell_probe`.

use crate::MachineError;
use crate::machine::{Inner, State};
use kiseki_config::load_cell::LoadCellConfig as Cfg;
use kiseki_host::HostError;
pub use kiseki_host::load_cell::{RawStats, ReadSummary};
use kiseki_proto::{LoadCellConfigEp, LoadCellError, LoadCellReading, WireError};
use std::path::Path;
use std::time::{Duration, Instant};

/// Longest `LOAD_CELL_READ`, s.
pub const MAX_READ_S: f64 = 120.0;

/// A load cell at run time.
#[derive(Debug, Clone)]
pub(crate) struct LoadCellRt {
    pub cfg: Cfg,
    /// The configuration sent to the device.
    pub wire: kiseki_proto::LoadCellConfig,
    /// The last configuration's result (bring-up or recover), or why it
    /// failed.
    pub ready: Result<(), String>,
    /// The tare of the last approach whose contact fit passed: taken in
    /// free air (a fit passes only with free travel before the contact).
    /// An approach whose tare lies the threshold or more from it is
    /// refused before it moves (the nozzle may rest on the bed). `None`
    /// until the first such approach since the start.
    pub free_tare: Option<i32>,
    /// The last approach ended pressed into the bed and Z could not move
    /// back (a fault, or the move back failed): the next approach is
    /// refused until Z has moved back up by its travel.
    pub pressed: Option<crate::load_cell_probe::Pressed>,
}

/// The wire configuration of `c` for a device ticking at `tick_rate_hz`.
pub(crate) fn wire_config(c: &Cfg, tick_rate_hz: f64) -> kiseki_proto::LoadCellConfig {
    kiseki_host::load_cell::config(
        c.index,
        c.gain,
        f64::from(c.rate_sps),
        tick_rate_hz,
        c.sample_delay_s,
    )
}

/// The device's name for messages.
fn device_name(cfg: &kiseki_config::PrinterConfig, d: usize) -> &str {
    cfg.devices.get(d).map_or("?", |x| x.name.as_str())
}

/// The warning for load cell `c` whose configuration failed with `why`.
fn warning(cfg: &kiseki_config::PrinterConfig, c: &Cfg, why: &str) -> String {
    format!(
        "load cell `{}` on device `{}`: {why}",
        c.name,
        device_name(cfg, c.device)
    )
}

/// Configure every load cell of `cfg` (bring-up). A failure is kept and
/// reported as a warning, not fatal: the machine runs, `LOAD_CELL_READ`
/// refuses with the reason.
pub(crate) fn connect<L: kiseki_link::BlockingLink>(
    cfg: &kiseki_config::PrinterConfig,
    devs: &mut [kiseki_host::trigger::Device<L>],
    warnings: &mut Vec<String>,
) -> Vec<LoadCellRt>
where
    L::Error: std::fmt::Debug,
{
    let mut out = Vec::new();
    for c in &cfg.load_cells {
        let Some(d) = devs.get_mut(c.device) else {
            continue;
        };
        let wire = wire_config(c, f64::from(d.info.caps.tick_rate_hz.max(1)));
        let ready = configure(&mut d.client, &wire, device_name(cfg, c.device), &cfg.file);
        if let Err(e) = &ready {
            warnings.push(warning(cfg, c, e));
        }
        out.push(LoadCellRt {
            cfg: c.clone(),
            wire,
            ready,
            free_tare: None,
            pressed: None,
        });
    }
    out
}

/// Send `wire` to the device `device`; the failure in words. An image
/// without the reader names the rebuild of that device from `file` (the
/// printer config).
fn configure<L: kiseki_link::BlockingLink>(
    client: &mut kiseki_host::Client<L>,
    wire: &kiseki_proto::LoadCellConfig,
    device: &str,
    file: &Path,
) -> Result<(), String>
where
    L::Error: std::fmt::Debug,
{
    match client.request::<LoadCellConfigEp>(wire) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(LoadCellError::NoSuchLoadCell)) | Err(HostError::Wire(WireError::UnknownKey)) => {
            Err(no_reader(device, file))
        }
        Ok(Err(e)) => Err(format!(
            "configuration refused: {}",
            kiseki_host::load_cell_error_text(e)
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// An image of `device` without the load-cell reader: what to rebuild.
fn no_reader(device: &str, file: &Path) -> String {
    if file.as_os_str().is_empty() {
        format!(
            "this firmware image has no load cell: rebuild device `{device}`'s image from the printer config with `cargo fw build`"
        )
    } else {
        format!(
            "this firmware image has no load cell: rebuild it with `cargo fw build --config {} --device {device}`",
            file.display()
        )
    }
}

/// The summary of a [`crate::Machine::load_cell_read`].
#[derive(Debug, Clone, PartialEq)]
pub struct LoadCellReadReport {
    /// The load cell's name.
    pub name: String,
    /// Its configured rate, conversions per second (the board's).
    pub rate_sps: u16,
    /// The time asked for, s.
    pub seconds: f64,
    /// The readings.
    pub summary: ReadSummary,
    /// Readings lost on the way: the device's batches full, the host's
    /// buffer full (the readings of each batch dropped). A batch lost on
    /// the link is not counted: it shows only as a long interval.
    pub dropped: u64,
}

/// A [`crate::Machine::load_cell_read`] in progress: the machine is locked
/// only for each poll.
pub(crate) struct ReadRun {
    name: String,
    rate_sps: u16,
    device: usize,
    index: u8,
    dwell: Duration,
    /// Conversion period, s (the configuration's).
    period: f64,
    /// Device ticks per second (its clock model).
    rate: f64,
    start: Instant,
    /// The ticks readings are kept between.
    from: u64,
    to: u64,
    /// When the last batch must have arrived.
    until: Duration,
    readings: Vec<(u64, LoadCellReading)>,
    dropped: u64,
    host_dropped0: u64,
}

/// Readings held for the telemetry tap at most, all cells together (the
/// tap takes them every 50 ms; 25 s of one cell at 80 per second).
pub(crate) const LC_TELE_CAP: usize = 2048;

/// One reading held for the tap.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LcTeleReading {
    /// Position of the cell in `Inner::load_cells`.
    pub cell: usize,
    /// Host instant of its tick (the device's clock model).
    pub at: Instant,
    /// Unwrapped device tick.
    pub tick: u64,
    /// Raw counts, `None`: failed.
    pub counts: Option<i32>,
}

/// A tare or trigger held for the tap.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LcTeleMark {
    /// Position of the cell in `Inner::load_cells`.
    pub cell: usize,
    /// When.
    pub at: Instant,
    /// `tare` or `trigger`.
    pub kind: &'static str,
    /// The tare, counts.
    pub counts: Option<i32>,
}

/// Marks held for the tap at most, all cells together (an approach adds
/// three; a reading-less run of marks past this drops the oldest).
pub(crate) const LC_TELE_MARKS: usize = 256;

/// Load-cell readings and marks waiting for the telemetry tap
/// (`docs/monitor.md` `load_cell`), filled from every batch the host takes
/// while the tap drains it.
///
/// Readings and marks are dropped together, oldest first: a mark older
/// than every reading held goes (counted), except the tare in force at
/// the oldest reading held, which is kept (`pinned`) until the tap takes
/// it. So every reading the tap takes comes with the tare that applied to
/// it, however long the machine is held (a bed mesh holds it for every
/// point).
#[derive(Debug, Default)]
pub(crate) struct LcTele {
    /// A tap with a feed takes them: set by its first take, cleared when
    /// it stops or loses its feed (no tap, or one without a feed: nothing
    /// held).
    pub on: bool,
    /// Oldest first, at most [`LC_TELE_CAP`].
    pub readings: std::collections::VecDeque<LcTeleReading>,
    /// Oldest first, at most [`LC_TELE_MARKS`].
    pub marks: std::collections::VecDeque<LcTeleMark>,
    /// Per cell: the tare in force when the marks before every reading
    /// held were dropped (none: no tare, or its approach ended).
    pub pinned: Vec<Option<LcTeleMark>>,
    /// Per cell (`Inner::load_cells` order): readings lost (by the device,
    /// the host's inbox, or over [`LC_TELE_CAP`]) not yet reported.
    pub dropped: Vec<u64>,
    /// Per cell: marks lost (dropped with the readings they covered) not
    /// yet reported.
    pub marks_dropped: Vec<u64>,
    /// Per device: the client's count of readings its inbox dropped when
    /// last looked at (none: not looked at since the tap took over).
    pub host_dropped: Vec<Option<u64>>,
}

/// What the tap took from [`LcTele`].
#[derive(Debug, Default)]
pub(crate) struct LcTaken {
    /// Oldest first.
    pub readings: Vec<LcTeleReading>,
    /// Oldest first.
    pub marks: Vec<LcTeleMark>,
    /// Per cell: readings lost.
    pub dropped: Vec<u64>,
    /// Per cell: marks lost.
    pub marks_dropped: Vec<u64>,
}

fn add_at(v: &mut Vec<u64>, i: usize, n: u64) {
    if v.len() <= i {
        v.resize(i + 1, 0);
    }
    v[i] += n;
}

impl LcTele {
    fn drop_count(&mut self, cell: usize, n: u64) {
        add_at(&mut self.dropped, cell, n);
    }

    /// Drop the oldest mark: a tare becomes the pinned one of its cell, an
    /// `end` clears it; whatever it replaces, and a trigger, is counted.
    fn pop_mark(&mut self) {
        let Some(m) = self.marks.pop_front() else {
            return;
        };
        if self.pinned.len() <= m.cell {
            self.pinned.resize(m.cell + 1, None);
        }
        let lost = match m.kind {
            "tare" => u64::from(self.pinned[m.cell].replace(m).is_some()),
            "end" => 1 + u64::from(self.pinned[m.cell].take().is_some()),
            _ => 1,
        };
        add_at(&mut self.marks_dropped, m.cell, lost);
    }

    /// Everything held, the pinned tares first.
    fn take(&mut self) -> LcTaken {
        let mut marks: Vec<LcTeleMark> = self.pinned.drain(..).flatten().collect();
        marks.extend(self.marks.drain(..));
        LcTaken {
            readings: self.readings.drain(..).collect(),
            marks,
            dropped: std::mem::take(&mut self.dropped),
            marks_dropped: std::mem::take(&mut self.marks_dropped),
        }
    }

    /// Readings and marks back inside their bounds: the oldest marks past
    /// [`LC_TELE_MARKS`] go, with the readings before them (a reading
    /// older than a dropped mark would lose its state); then every mark
    /// older than the oldest reading held.
    fn trim(&mut self) {
        while self.marks.len() > LC_TELE_MARKS {
            let at = self.marks[0].at;
            self.pop_mark();
            while self.readings.front().is_some_and(|r| r.at < at) {
                if let Some(o) = self.readings.pop_front() {
                    self.drop_count(o.cell, 1);
                }
            }
        }
        if let Some(oldest) = self.readings.front().map(|r| r.at) {
            while self.marks.front().is_some_and(|m| m.at < oldest) {
                self.pop_mark();
            }
        }
    }
}

impl Inner {
    /// The load-cell batches device `dev` has received, taken; their
    /// readings are also held for the telemetry tap while it drains them.
    /// Every batch the host keeps goes through here; only the leftovers
    /// thrown away before a stream starts are taken from the client
    /// directly (stale: a straggler from minutes before would be timed a
    /// tick wrap off).
    pub(crate) fn take_load_cell(&mut self, dev: usize) -> Vec<kiseki_proto::LoadCellBatch> {
        let v = self.devs[dev].client.take_load_cell();
        if !self.lc_tele.on {
            return v;
        }
        // Whole batches the client's inbox dropped since the last look, put
        // on the device's first cell (a device streams one cell at a time).
        let host = self.devs[dev].client.load_cell_readings_dropped();
        let t = &mut self.lc_tele;
        if t.host_dropped.len() <= dev {
            t.host_dropped.resize(dev + 1, None);
        }
        let before = t.host_dropped[dev].replace(host);
        if let Some(n) = before.map(|b| host.saturating_sub(b)).filter(|n| *n > 0)
            && let Some(cell) = self.load_cells.iter().position(|l| l.cfg.device == dev)
        {
            self.lc_tele.drop_count(cell, n);
        }
        if v.is_empty() {
            return v;
        }
        let now = self.clock().now();
        let clk = &self.devs[dev].clock;
        for b in &v {
            let Some(cell) = self
                .load_cells
                .iter()
                .position(|l| l.cfg.device == dev && l.cfg.index == b.load_cell)
            else {
                continue;
            };
            let t = &mut self.lc_tele;
            if b.dropped > 0 {
                t.drop_count(cell, u64::from(b.dropped));
            }
            for s in b.samples.iter().take(usize::from(b.count)) {
                let tick = clk.extend_near(s.tick, now);
                t.readings.push_back(LcTeleReading {
                    cell,
                    at: clk.instant_at(tick as f64),
                    tick,
                    counts: match s.reading {
                        LoadCellReading::Raw(v) => Some(v),
                        LoadCellReading::Failed(_) => None,
                    },
                });
                if t.readings.len() > LC_TELE_CAP
                    && let Some(o) = t.readings.pop_front()
                {
                    t.drop_count(o.cell, 1);
                }
            }
        }
        self.lc_tele.trim();
        v
    }

    /// Hold a mark of load cell `name` for the tap (while it drains).
    pub(crate) fn lc_tele_mark(
        &mut self,
        name: &str,
        at: Instant,
        kind: &'static str,
        counts: Option<i32>,
    ) {
        if !self.lc_tele.on {
            return;
        }
        if let Some(cell) = self.load_cells.iter().position(|l| l.cfg.name == name) {
            self.lc_tele.marks.push_back(LcTeleMark {
                cell,
                at,
                kind,
                counts,
            });
            self.lc_tele.trim();
        }
    }

    /// What the tap takes: the readings and marks held (a pinned tare
    /// first), and the lost counts; from now on readings are held until
    /// [`Inner::lc_tele_off`].
    pub(crate) fn lc_tele_drain(&mut self) -> LcTaken {
        self.lc_tele.on = true;
        self.lc_tele.take()
    }

    /// The tap stopped or lost its feed: nothing held from now on.
    pub(crate) fn lc_tele_off(&mut self) {
        self.lc_tele = LcTele::default();
    }
}

impl Inner {
    /// Re-send every load cell's configuration (recover: a device that
    /// lost it, by a reset, gets it back; the chip is reset and settles
    /// again). A failure is kept, not fatal, and reported as a warning
    /// ([`crate::Machine::take_warnings`]). A halt requested meanwhile ends
    /// the recover before the next configuration.
    pub(crate) fn load_cells_reconfigure(
        &mut self,
        halt_point: impl Fn(&Self) -> Result<(), MachineError>,
    ) -> Result<(), MachineError> {
        for i in 0..self.load_cells.len() {
            halt_point(self)?;
            let (d, wire) = (self.load_cells[i].cfg.device, self.load_cells[i].wire);
            let dname = device_name(&self.cfg, d).to_owned();
            let file = self.cfg.file.clone();
            let Some(dv) = self.devs.get_mut(d) else {
                continue;
            };
            let ready = configure(&mut dv.client, &wire, &dname, &file);
            if let Err(e) = &ready {
                let w = warning(&self.cfg, &self.load_cells[i].cfg, e);
                self.late_warnings.push(w);
            }
            self.load_cells[i].ready = ready;
        }
        Ok(())
    }

    /// The load cell `name` (`None`: the only one).
    fn load_cell_named(&self, name: Option<&str>) -> Result<&LoadCellRt, MachineError> {
        let names = || {
            self.load_cells
                .iter()
                .map(|l| format!("`{}`", l.cfg.name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match name {
            _ if self.load_cells.is_empty() => Err(MachineError::Refused(
                "no load cell is configured: the printer config has no `load-cell` node".into(),
            )),
            None if self.load_cells.len() > 1 => Err(MachineError::Refused(format!(
                "name the load cell with LOAD_CELL=; load cells: {}",
                names()
            ))),
            None => Ok(&self.load_cells[0]),
            Some(n) => self
                .load_cells
                .iter()
                .find(|l| l.cfg.name == n)
                .ok_or_else(|| {
                    MachineError::Refused(format!("no load cell `{n}`; load cells: {}", names()))
                }),
        }
    }

    fn dev_err(&self, d: usize, e: HostError) -> MachineError {
        MachineError::Device {
            device: self.dname(d),
            source: e,
        }
    }

    /// Start streaming the raw readings of load cell `name` for `dwell`
    /// ([`crate::Machine::load_cell_read`]). A stream started whose reply
    /// was lost is turned off again (best effort) before the error.
    pub(crate) fn load_cell_read_start(
        &mut self,
        name: Option<&str>,
        dwell: Duration,
    ) -> Result<ReadRun, MachineError> {
        let lc = self.load_cell_named(name)?.clone();
        if let Err(why) = &lc.ready {
            return Err(MachineError::Refused(format!(
                "load cell `{}` is not configured: {why}",
                lc.cfg.name
            )));
        }
        let d = lc.cfg.device;
        let idx = lc.cfg.index;
        let clk = self.clock();
        let rate = self.devs[d].clock.rate.max(1.0);
        let period = 1.0 / f64::from(lc.cfg.rate_sps.max(1));
        let _ = self.devs[d].client.take_load_cell();
        let host_dropped0 = self.devs[d].client.load_cell_readings_dropped();
        if let Err(e) = self.devs[d].client.load_cell_stream(idx, 1) {
            // The request may have reached the device (a lost reply).
            let _ = self.devs[d].client.load_cell_stream(idx, 0);
            let _ = self.devs[d].client.take_load_cell();
            return Err(self.dev_err(d, e));
        }
        let start = clk.now();
        // Readings stamped from now on, for `dwell` (their ticks are
        // back-dated by the sample delay: the window is in that time).
        let from = self.devs[d].clock.tick_at(start);
        let to = from + (dwell.as_secs_f64() * rate) as u64;
        // A batch of LOAD_CELL_BATCH_LEN leaves at most every
        // LOAD_CELL_BATCH_MIN_MS: wait for the last one, with slack.
        let until = dwell
            + Duration::from_secs_f64(
                (kiseki_proto::LOAD_CELL_BATCH_LEN as f64 + 1.0) * period
                    + lc.cfg.sample_delay_s.max(0.0),
            )
            + Duration::from_millis(2 * u64::from(kiseki_proto::LOAD_CELL_BATCH_MIN_MS) + 10);
        Ok(ReadRun {
            name: lc.cfg.name.clone(),
            rate_sps: lc.cfg.rate_sps,
            device: d,
            index: idx,
            dwell,
            period,
            rate,
            start,
            from,
            to,
            until,
            readings: Vec::new(),
            dropped: 0,
            host_dropped0,
        })
    }

    /// One pass of a read: the machine serviced, the readings received
    /// so far kept. `Ok(true)` once the read's time is over; an error on
    /// a fault, a halt or an abort.
    pub(crate) fn load_cell_read_poll(&mut self, run: &mut ReadRun) -> Result<bool, MachineError> {
        if let State::Faulted(r) = &self.state {
            return Err(MachineError::Faulted(r.clone()));
        }
        if self.abort.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(match self.halt_gate.pending() {
                Some(r) => MachineError::Faulted(r),
                None => MachineError::Refused("load cell read aborted".into()),
            });
        }
        if let Err(l) = self.service(&[]) {
            return Err(self.fault_lost(l));
        }
        let clk = self.clock();
        let now = clk.now();
        let d = run.device;
        if let Err(e) = self.devs[d].client.pump(Duration::ZERO) {
            return Err(self.dev_err(d, e));
        }
        let batches = self.take_load_cell(d);
        let dv = &mut self.devs[d];
        for b in batches {
            if b.load_cell != run.index {
                continue;
            }
            run.dropped += u64::from(b.dropped);
            for s in b.samples.iter().take(usize::from(b.count)) {
                let t = dv.clock.extend_near(s.tick, now);
                if t >= run.from && t <= run.to {
                    run.readings.push((t, s.reading));
                }
            }
        }
        Ok(clk.elapsed(run.start) >= run.until)
    }

    /// End a read: the stream off whatever `r` (the polls' result) is,
    /// then the summary.
    pub(crate) fn load_cell_read_finish(
        &mut self,
        mut run: ReadRun,
        r: Result<(), MachineError>,
    ) -> Result<LoadCellReadReport, MachineError> {
        let d = run.device;
        let off = self.devs[d].client.load_cell_stream(run.index, 0);
        let _ = self.take_load_cell(d);
        r?;
        off.map_err(|e| self.dev_err(d, e))?;
        run.dropped += self.devs[d]
            .client
            .load_cell_readings_dropped()
            .saturating_sub(run.host_dropped0);
        run.readings.sort_by_key(|r| r.0);
        if run.readings.is_empty() {
            let secs = run.dwell.as_secs_f64();
            // Shorter than about two conversions (and the chip's batching):
            // no reading is expected, nothing is wrong with the reader.
            let short =
                secs < 2.0 * run.period + 0.001 * f64::from(kiseki_proto::LOAD_CELL_BATCH_MIN_MS);
            return Err(MachineError::Refused(if short {
                format!(
                    "load cell `{}`: no reading in {secs:.3} s, shorter than two conversions at {} SPS: read for longer",
                    run.name, run.rate_sps
                )
            } else {
                format!(
                    "load cell `{}`: no reading in {secs:.1} s: check that the chip is powered and the device image has the load-cell reader",
                    run.name
                )
            }));
        }
        let t0 = run.readings[0].0;
        let timed: Vec<(f64, LoadCellReading)> = run
            .readings
            .iter()
            .map(|(t, r)| ((t - t0) as f64 / run.rate, *r))
            .collect();
        Ok(LoadCellReadReport {
            name: run.name,
            rate_sps: run.rate_sps,
            seconds: run.dwell.as_secs_f64(),
            summary: kiseki_host::load_cell::summarise(&timed),
            dropped: run.dropped,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn reading(cell: usize, at: Instant) -> LcTeleReading {
        LcTeleReading {
            cell,
            at,
            tick: 0,
            counts: Some(1),
        }
    }

    fn mark(cell: usize, at: Instant, kind: &'static str) -> LcTeleMark {
        LcTeleMark {
            cell,
            at,
            kind,
            counts: (kind == "tare").then_some(7),
        }
    }

    /// Marks older than every reading held go, counted, but the tare in
    /// force at the oldest reading is kept and taken first; an ended
    /// approach's tare is not kept.
    #[test]
    fn marks_go_with_the_readings_they_covered_but_the_tare_in_force_stays() {
        let t0 = kiseki_time::Clock::real().now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut t = LcTele::default();
        // Approach 1 (tare, trigger, end), approach 2 (tare, trigger, ...).
        for (ms, k) in [
            (0, "tare"),
            (5, "trigger"),
            (9, "end"),
            (10, "tare"),
            (15, "trigger"),
        ] {
            t.marks.push_back(mark(0, at(ms), k));
        }
        // Only approach 2's readings after its trigger are left.
        t.readings.push_back(reading(0, at(16)));
        t.trim();
        assert!(t.marks.is_empty());
        assert_eq!(t.pinned[0].unwrap().at, at(10));
        // Approach 1: 3 marks; approach 2's trigger.
        assert_eq!(t.marks_dropped, [4]);
        // Approach 2 ends, then everything before a later reading goes:
        // its tare no longer applies, so it goes too.
        t.marks.push_back(mark(0, at(20), "end"));
        t.readings.clear();
        t.readings.push_back(reading(0, at(30)));
        t.trim();
        assert!(t.pinned[0].is_none() && t.marks.is_empty());
        assert_eq!(t.marks_dropped, [6]);
    }

    /// Past the mark bound the oldest marks go with the readings before
    /// them, so no reading held loses the mark state that applied to it.
    #[test]
    fn past_the_mark_bound_the_readings_before_the_marks_dropped_go() {
        let t0 = kiseki_time::Clock::real().now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut t = LcTele::default();
        t.readings.push_back(reading(0, at(0)));
        for i in 0..=LC_TELE_MARKS as u64 {
            let k = ["tare", "trigger", "end"][(i % 3) as usize];
            t.marks.push_back(mark(0, at(10 * i + 5), k));
            t.readings.push_back(reading(0, at(10 * i + 7)));
        }
        t.trim();
        assert_eq!(t.marks.len(), LC_TELE_MARKS);
        // The first tare is pinned; the readings before it are gone.
        assert_eq!(t.pinned[0].unwrap().at, at(5));
        assert_eq!(t.readings.front().unwrap().at, at(7));
        assert_eq!(t.dropped, [1]);
        let taken = t.take();
        assert_eq!(taken.marks[0].at, at(5));
        assert_eq!(taken.marks.len(), LC_TELE_MARKS + 1);
        assert!(t.pinned.is_empty() && t.marks.is_empty());
    }
}
