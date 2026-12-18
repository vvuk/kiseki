// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `halt-test`: the precise-pio bench image's self-test of the exact halt
//! (run by the firmware once at boot: `fw/kiseki-fw-rp/src/pio_halt_test.rs`,
//! `docs/rp2040.md` "The halt's self-test"), read from the
//! `kiseki/system/timing` pages it borrows and judged here.

use kiseki_proto::TickTiming;

/// The firmware's `MAGIC`: the test ran (layout 2).
pub const MAGIC: u32 = 0x4854_0002;
/// Halts the sweep makes (`pio_run::sweep`: 22 731); fewer means a
/// combination's samples were refused.
pub const MIN_HALTS: u32 = 20_000;
/// Longest halt allowed, `CTRL` store to return, in device ticks: the
/// longest path through `Steps::halt` counted from the disassembly (every
/// branch taken where longer, 4 machines, 8 FIFO words each, loads and
/// stores 2 cycles, taken branches 3) is 2 765 cycles to the last falling
/// edge (22.1 us), the device tick's resolution 1 us more. Without bus
/// contention: USB and DMA traffic can add a few us, but none runs during
/// the boot self-test.
pub const MAX_HALT_US: u32 = 24;
/// Every program address (0 to 16).
const ALL_ADDR: u32 = 0x1_FFFF;
/// STEP high at 10 to 13: `SMx_ADDR` shows the instruction whose delay
/// runs.
const HIGH_CURRENT: u32 = 0x3C00;
/// STEP high at 11 to 14 or 0: it shows the next one.
const HIGH_NEXT: u32 = 0x7801;

/// The result as the pages carry it (`pio_halt_test::word`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HaltTest {
    pub ran: u32,
    pub boot: u32,
    pub side: u32,
    pub join: u32,
    pub y_a: u32,
    pub y_b: u32,
    pub halts: u32,
    pub planned: u32,
    pub steps: u32,
    pub pulses: u32,
    pub dropped: u32,
    pub mismatch: u32,
    pub unknown: u32,
    pub addr: u32,
    pub addr_high: u32,
    pub counter_empty: u32,
    pub first_bad: u32,
    /// The longest halt (device ticks).
    pub halt_us: u32,
    /// Halts whose STEP level read differed from a later read or the pad.
    pub level_bad: u32,
    /// Drains that left a FIFO not empty.
    pub drain_bad: u32,
    /// Halts of the motion whose count was unknown, since boot.
    pub motion_unknown: u32,
}

impl HaltTest {
    /// From the pages (`fw/kiseki-fw-rp/src/tick_stats.rs`,
    /// `with_halt_test`).
    pub fn from_timing(t: &TickTiming) -> Self {
        let h = t.step_late_hist;
        Self {
            ran: t.step_entries,
            steps: t.step_steps,
            halts: t.step_busy,
            mismatch: t.step_run_max,
            unknown: t.step_late_max,
            side: h[0],
            join: h[1],
            y_a: h[2],
            y_b: h[3],
            addr: h[4],
            addr_high: h[5],
            counter_empty: h[6],
            pulses: t.step_pulses,
            dropped: t.step_dirs,
            first_bad: t.step_capped,
            halt_us: t.step_merged,
            motion_unknown: t.step_held,
            boot: t.step_lost,
            level_bad: t.step_fill_ticks,
            planned: t.step_fill[0],
            drain_bad: t.step_fill[1],
        }
    }

    /// The report: one line per check, `PASS`/`FAIL` each, and whether all
    /// passed.
    pub fn judge(&self) -> (Vec<String>, bool) {
        let mut out = Vec::new();
        let mut all = true;
        let mut line = |ok: bool, s: String| {
            all &= ok;
            out.push(format!("{} {s}", if ok { "PASS" } else { "FAIL" }));
        };
        if self.ran != MAGIC {
            line(
                false,
                format!(
                    "self-test not run (word {:#010x}): not a precise-pio bench image, or an older one",
                    self.ran
                ),
            );
            return (out, false);
        }
        let b = |w: u32, i: u32| w >> i & 1;
        line(
            self.boot == 0,
            format!(
                "0 no fault force noted at boot: at the test's start {}, at its end {} (want 0 0: the output stays armable)",
                b(self.boot, 0),
                b(self.boot, 1)
            ),
        );
        // Per level: bit 1 DBG_PADOUT after the settle, 2 after 64
        // cycles, 4 and 5 GPIO_IN the same.
        let settled = |w: u32| w & 0x36;
        line(
            settled(self.side) == 0x36 && settled(self.side >> 8) == 0 && self.side >> 16 & 3 == 0,
            format!(
                "1 forced side-set on a disabled machine, DBG_PADOUT/GPIO_IN: before {}/{}; side 1: next load {}/{}, settled {}/{}, 64 cycles {}/{}; side 0: next load {}/{}, settled {}/{}, 64 cycles {}/{} (want settled and 64 cycles 1/1 then 0/0; the next load is the latency, not judged)",
                b(self.side, 16),
                b(self.side, 17),
                b(self.side, 0),
                b(self.side, 3),
                b(self.side, 1),
                b(self.side, 4),
                b(self.side, 2),
                b(self.side, 5),
                b(self.side, 8),
                b(self.side, 11),
                b(self.side, 9),
                b(self.side, 12),
                b(self.side, 10),
                b(self.side, 13)
            ),
        );
        let j = self.join;
        let rx_a = j >> 29 & 7;
        line(
            j & 0xF == 3
                && j >> 4 & 0xF == 0
                && b(j, 8) == 1
                && b(j, 28) == 1
                && rx_a == 1
                && self.y_a == 21
                && self.y_b == 22
                && b(self.side, 24) == 0,
            format!(
                "2 FIFOs: TX {} words, after the drain TX {} (read back empty {}); FJOIN_TX cleared: next load TX {} RX {}, settled TX {}; set again: TX {}; second drain empty {}; forced push: RX level after the settle {} then Y {} (want 21); RXF read at once: Y {} (want 22), RXUNDER {} (want 3, 0, 1; 1, 1, 21, 22, 0; the join's flush is not judged)",
                j & 0xF,
                j >> 4 & 0xF,
                b(j, 8),
                j >> 12 & 0xF,
                j >> 16 & 0x7,
                j >> 20 & 0xF,
                j >> 24 & 0xF,
                b(j, 28),
                rx_a,
                self.y_a,
                self.y_b,
                b(self.side, 24)
            ),
        );
        line(
            self.halts >= MIN_HALTS
                && self.halts == self.planned
                && self.mismatch == 0
                && self.unknown == 0
                && self.counter_empty == 0
                && self.pulses > 0
                && self.pulses.wrapping_add(self.dropped) == self.steps,
            format!(
                "3 exact halt: {} halts of {} planned, {} steps written = {} counted by PIO1 + {} dropped by the halts; {} mismatched, {} unknown, {} counter reads empty{}",
                self.halts,
                self.planned,
                self.steps,
                self.pulses,
                self.dropped,
                self.mismatch,
                self.unknown,
                self.counter_empty,
                if self.mismatch > 0 {
                    format!(
                        " (first: combination {}, offset {} cycles)",
                        self.first_bad & 0xFF,
                        self.first_bad >> 8
                    )
                } else {
                    String::new()
                }
            ),
        );
        line(
            self.level_bad == 0,
            format!(
                "3 STEP level read by the halt equal to a later read and to the pad: {} halts differed (want 0)",
                self.level_bad
            ),
        );
        line(
            self.drain_bad == 0,
            format!(
                "3 the arm's drain left a FIFO not empty: {} times (want 0)",
                self.drain_bad
            ),
        );
        line(
            self.halt_us <= MAX_HALT_US,
            format!(
                "3 longest halt {} us (want at most {MAX_HALT_US}: the last falling edge after the stop)",
                self.halt_us
            ),
        );
        line(
            self.addr == ALL_ADDR,
            format!(
                "3 addresses seen at the halts {:#07x} (want {ALL_ADDR:#07x}: all 17)",
                self.addr
            ),
        );
        let reading = if self.addr_high & !HIGH_CURRENT == 0 && self.addr_high != 0 {
            Some("the instruction whose delay runs (10 to 13)")
        } else if self.addr_high & !HIGH_NEXT == 0 && self.addr_high & 0x4001 != 0 {
            Some("the next instruction (11 to 14, or 0 after the last step)")
        } else {
            None
        };
        line(
            reading.is_some(),
            format!(
                "3 SMx_ADDR during a delay shows {} (addresses with STEP high {:#07x})",
                reading.unwrap_or("neither reading"),
                self.addr_high
            ),
        );
        line(
            self.motion_unknown == 0,
            format!(
                "halts of the motion with an unknown count since boot: {}",
                self.motion_unknown
            ),
        );
        (out, all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> HaltTest {
        HaltTest {
            ran: MAGIC,
            // Settled and later 1/1 for side 1, 0/0 for side 0; the next
            // load stale for side 0 (as the part showed).
            side: 0x36 | 0x01 | 0x0100,
            join: 3 | 1 << 8 | 3 << 12 | 1 << 28 | 1 << 29,
            y_a: 21,
            y_b: 22,
            halts: 22_731,
            planned: 22_731,
            steps: 300_000,
            pulses: 160_000,
            dropped: 140_000,
            addr: ALL_ADDR,
            addr_high: HIGH_NEXT,
            halt_us: 11,
            ..HaltTest::default()
        }
    }

    #[test]
    fn a_good_part_passes_under_either_reading() {
        let (lines, ok) = good().judge();
        assert!(ok, "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("the next instruction")));
        let current = HaltTest {
            addr_high: HIGH_CURRENT,
            ..good()
        };
        assert!(current.judge().1, "{:?}", current.judge().0);
    }

    #[test]
    fn each_failure_fails() {
        let cases: [(&str, HaltTest); 17] = [
            ("not run", HaltTest::default()),
            (
                "old layout",
                HaltTest {
                    ran: 0x4854_0001,
                    ..good()
                },
            ),
            ("boot force", HaltTest { boot: 2, ..good() }),
            (
                "pad settled",
                HaltTest {
                    side: good().side | 1 << 9,
                    ..good()
                },
            ),
            (
                "pad side 1",
                HaltTest {
                    side: good().side & !2,
                    ..good()
                },
            ),
            (
                "pin later",
                HaltTest {
                    side: good().side & !(1 << 5),
                    ..good()
                },
            ),
            (
                "before",
                HaltTest {
                    side: good().side | 1 << 16,
                    ..good()
                },
            ),
            (
                "drain",
                HaltTest {
                    join: good().join | 2 << 4,
                    ..good()
                },
            ),
            (
                "rx level",
                HaltTest {
                    join: good().join | 1 << 30,
                    ..good()
                },
            ),
            ("y", HaltTest { y_a: 0, ..good() }),
            (
                "mismatch",
                HaltTest {
                    mismatch: 1,
                    ..good()
                },
            ),
            (
                "planned",
                HaltTest {
                    planned: 22_732,
                    ..good()
                },
            ),
            (
                "sum",
                HaltTest {
                    dropped: 139_999,
                    ..good()
                },
            ),
            (
                "level",
                HaltTest {
                    level_bad: 1,
                    ..good()
                },
            ),
            (
                "drain bad",
                HaltTest {
                    drain_bad: 1,
                    ..good()
                },
            ),
            (
                "addr",
                HaltTest {
                    addr: 0x1_FFB7,
                    ..good()
                },
            ),
            (
                "slow",
                HaltTest {
                    halt_us: 25,
                    ..good()
                },
            ),
        ];
        for (name, c) in cases {
            assert!(!c.judge().1, "{name} passed");
        }
        assert!(
            !HaltTest {
                motion_unknown: 1,
                ..good()
            }
            .judge()
            .1
        );
        assert!(
            !HaltTest {
                unknown: 1,
                ..good()
            }
            .judge()
            .1
        );
    }

    /// The hardware run of the first layout's failures, in the new layout:
    /// the next load stale for side 0 alone is not a failure.
    #[test]
    fn the_latency_of_the_next_load_is_reported_not_judged() {
        let t = HaltTest {
            side: 0x36 | 0x01 | 0x08 | 0x0100,
            ..good()
        };
        let (lines, ok) = t.judge();
        assert!(ok, "{lines:?}");
        assert!(lines[1].contains("side 0: next load 1/0"), "{}", lines[1]);
    }

    /// The second hardware run's words (SKR Pico, four boots alike): check
    /// 2 read the RX level by the very next load after the forced push and
    /// saw 0, with the pushed word in `RXF`. That is the only failure; the
    /// self-test now reads the level after the settle.
    #[test]
    fn the_rx_level_read_by_the_next_load_fails_check_2_alone() {
        let t = HaltTest {
            side: 0x13E,
            join: 0x1000_3103,
            y_a: 21,
            y_b: 22,
            halts: 22_731,
            planned: 22_731,
            steps: 437_167,
            pulses: 216_272,
            dropped: 220_895,
            addr: ALL_ADDR,
            addr_high: 0x7801,
            ..good()
        };
        let (lines, ok) = t.judge();
        assert!(!ok);
        let failed: Vec<_> = lines.iter().filter(|l| l.starts_with("FAIL")).collect();
        assert_eq!(failed.len(), 1, "{lines:?}");
        assert!(
            failed[0].contains("RX level after the settle 0 then Y 21"),
            "{}",
            failed[0]
        );
        let fixed = HaltTest {
            join: t.join | 1 << 29,
            ..t
        };
        assert!(fixed.judge().1, "{:?}", fixed.judge().0);
    }

    #[test]
    fn reads_the_pages_the_firmware_fills() {
        let t = TickTiming {
            step_entries: MAGIC,
            step_steps: 7,
            step_busy: 6,
            step_run_max: 5,
            step_late_max: 4,
            step_late_hist: [1, 2, 3, 8, 9, 10, 11],
            step_pulses: 12,
            step_dirs: 13,
            step_capped: 14,
            step_merged: 16,
            step_held: 15,
            step_lost: 17,
            step_fill_ticks: 18,
            step_fill: [19, 20, 0],
            ..TickTiming::default()
        };
        let h = HaltTest::from_timing(&t);
        assert_eq!(
            (h.ran, h.steps, h.halts, h.mismatch, h.unknown),
            (MAGIC, 7, 6, 5, 4)
        );
        assert_eq!(
            (
                h.side,
                h.join,
                h.y_a,
                h.y_b,
                h.addr,
                h.addr_high,
                h.counter_empty
            ),
            (1, 2, 3, 8, 9, 10, 11)
        );
        assert_eq!(
            (
                h.pulses,
                h.dropped,
                h.first_bad,
                h.halt_us,
                h.motion_unknown
            ),
            (12, 13, 14, 16, 15)
        );
        assert_eq!(
            (h.boot, h.level_bad, h.planned, h.drain_bad),
            (17, 18, 19, 20)
        );
    }
}
