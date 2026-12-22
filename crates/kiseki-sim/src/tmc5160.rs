// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated TMC5160 on SPI (ksk-fu66), at datagram level: the device's
//! job runs the real `kiseki_fw_core::tmc_spi::plan` datagrams through
//! [`SimTmc5160::datagram`] and checks the reply with `tmc_spi::finish`,
//! as the firmware does on its SPI bus.
//!
//! Modelled (TMC5160A datasheet Rev. 1.17): the pipelined reply (status
//! byte, then the data of the previous datagram: the register a read
//! addressed, or the value a write sent; section 4.1.1, pp. 23-24); the
//! status byte's reset_flag and driver_error (4.1.2, p. 24); GSTAT
//! write-1-to-clear with `reset` set after power-up (p. 33); IOIN VERSION
//! 0x30 (p. 34); write-only registers (GLOBALSCALER, IHOLD_IRUN,
//! TPOWERDOWN, TPWMTHRS, ...) read 0; DRV_STATUS standstill and CS_ACTUAL
//! (IRUN while enabled, bits 20..16, p. 56); GLOBALSCALER keeps 8 bits
//! (256 = full scale is kept as 0, p. 36); MSCNT follows the STEP pulses
//! as the simulated TMC2209's does (`tmc.rs`). Faults: [`SpiFault`].

use kiseki_fw_core::tmc_spi::{self, Datagram};
use kiseki_proto::DriverError;
use std::collections::BTreeMap;

/// Registers the simulation gives meaning to.
pub mod reg {
    /// GCONF.
    pub const GCONF: u8 = 0x00;
    /// GSTAT.
    pub const GSTAT: u8 = 0x01;
    /// IOIN.
    pub const IOIN: u8 = 0x04;
    /// GLOBALSCALER.
    pub const GLOBALSCALER: u8 = 0x0B;
    /// IHOLD_IRUN.
    pub const IHOLD_IRUN: u8 = 0x10;
    /// MSCNT.
    pub const MSCNT: u8 = 0x6A;
    /// CHOPCONF.
    pub const CHOPCONF: u8 = 0x6C;
    /// DRV_STATUS.
    pub const DRV_STATUS: u8 = 0x6F;
}

/// Injectable faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpiFault {
    /// Behaves.
    #[default]
    None,
    /// No chip answers: MISO reads all ones (unpowered logic or nothing
    /// in the socket).
    Absent,
    /// Writes arrive corrupted (one data bit flipped on the wire): the
    /// chip applies and mirrors the corrupted value.
    CorruptWrites,
    /// Only writes to the write-only current registers (GLOBALSCALER,
    /// IHOLD_IRUN) arrive corrupted: nothing reads them back, so only the
    /// device's mirror check can catch this.
    CorruptWriteOnly,
    /// MISO held low (shorted, or a chip whose SDO is stuck low): every
    /// reply reads all zeros.
    MisoLow,
    /// The chip reports a driver error (GSTAT.drv_err) and
    /// overtemperature (DRV_STATUS.ot).
    DriverError,
}

/// Registers that read back what was written (RW: GCONF p. 32, CHOPCONF
/// p. 51; COOLCONF 0x6D and PWMCONF 0x70 are W in the register tables).
fn readable(r: u8) -> bool {
    matches!(r, reg::GCONF | reg::CHOPCONF)
}

/// Register widths the chip keeps: GLOBALSCALER is 8 bits (p. 36; a
/// written 256 is full scale, kept as 0). The mirror still returns the
/// 32 bits received (4.1.1, p. 23).
fn kept(r: u8, data: u32) -> u32 {
    if r == reg::GLOBALSCALER {
        data & 0xFF
    } else {
        data
    }
}

/// One simulated chip.
#[derive(Debug, Clone)]
pub struct SimTmc5160 {
    regs: BTreeMap<u8, u32>,
    /// What the next datagram shifts out after the status byte.
    next: u32,
    /// The motor's ENABLE is active (CS_ACTUAL then reports IRUN).
    pub enabled: bool,
    /// Injected fault.
    pub fault: SpiFault,
    /// Every command latched, as (address byte, data).
    pub log: Vec<(u8, u32)>,
    pub(crate) pulses: crate::tmc::Pulses,
}

impl Default for SimTmc5160 {
    fn default() -> Self {
        Self::new()
    }
}

impl SimTmc5160 {
    /// Power-up state: GSTAT.reset set, CHOPCONF with TOFF 0 (driver off).
    pub fn new() -> Self {
        let mut regs = BTreeMap::new();
        regs.insert(reg::GSTAT, 1);
        regs.insert(reg::GCONF, 1 << 3);
        Self {
            regs,
            next: 0,
            enabled: false,
            fault: SpiFault::None,
            log: Vec::new(),
            pulses: crate::tmc::Pulses::default(),
        }
    }

    /// Register value as written (also write-only ones).
    pub fn raw(&self, r: u8) -> u32 {
        self.regs.get(&r).copied().unwrap_or(0)
    }

    /// `up` STEP pulses at `at` with DIR low, less than 0: with DIR high.
    pub fn stepped(&mut self, up: i64, at: std::time::Instant) {
        if self.fault != SpiFault::Absent {
            self.pulses.stepped(self.raw(reg::CHOPCONF), up, at);
            let n = crate::tmc::mscnt_after(self.raw(reg::MSCNT), self.raw(reg::CHOPCONF), up);
            self.regs.insert(reg::MSCNT, n);
        }
    }

    /// [`crate::SimTmcBus::set_mscnt`].
    pub(crate) fn set_mscnt(&mut self, counts: u32) {
        self.regs.insert(reg::MSCNT, counts);
    }

    /// Power cycle: every register back to its reset value.
    pub fn power_cycle(&mut self) {
        let (enabled, fault) = (self.enabled, self.fault);
        *self = Self::new();
        self.enabled = enabled;
        self.fault = fault;
    }

    fn read(&self, r: u8) -> u32 {
        match r {
            reg::IOIN => 0x30 << 24,
            reg::GSTAT => {
                self.raw(reg::GSTAT)
                    | if self.fault == SpiFault::DriverError {
                        2
                    } else {
                        0
                    }
            }
            reg::DRV_STATUS => {
                let cs = if self.enabled {
                    (self.raw(reg::IHOLD_IRUN) >> 8) & 0x1F
                } else {
                    0
                };
                let ot = if self.fault == SpiFault::DriverError {
                    1 << 25
                } else {
                    0
                };
                self.pulses.stst() | (cs << 16) | ot
            }
            reg::MSCNT => self.pulses.mscnt(self.raw(r)),
            r if readable(r) => self.raw(r),
            _ => 0,
        }
    }

    fn status(&self) -> u8 {
        let g = self.read(reg::GSTAT);
        (g & 3) as u8 | 1 << 3
    }

    /// One datagram on the bus with this chip selected: the reply, then the
    /// command takes effect at chip select rising.
    pub fn datagram(&mut self, out: &Datagram) -> Datagram {
        if self.fault == SpiFault::Absent {
            return [0xFF; tmc_spi::DATAGRAM_LEN];
        }
        let reply = if self.fault == SpiFault::MisoLow {
            [0; tmc_spi::DATAGRAM_LEN]
        } else {
            tmc_spi::datagram(self.status(), self.next)
        };
        let (addr, mut data) = tmc_spi::parse(out);
        let r = addr & 0x7F;
        if addr & tmc_spi::WRITE != 0 {
            let write_only = matches!(r, reg::GLOBALSCALER | reg::IHOLD_IRUN);
            if self.fault == SpiFault::CorruptWrites
                || (self.fault == SpiFault::CorruptWriteOnly && write_only)
            {
                data ^= 1 << 9;
            }
            if r == reg::GSTAT {
                let g = self.raw(reg::GSTAT) & !data;
                self.regs.insert(reg::GSTAT, g);
            } else if r != reg::MSCNT {
                self.regs.insert(r, kept(r, data));
            }
            self.next = data;
        } else {
            self.next = self.read(r);
        }
        self.log.push((addr, data));
        reply
    }

    /// Run one register job as the firmware does (two datagrams, the
    /// second reply checked).
    pub fn job(&mut self, op: tmc_spi::Op) -> Result<u32, DriverError> {
        let [a, b] = tmc_spi::plan(op)?;
        self.datagram(&a);
        let back = self.datagram(&b);
        tmc_spi::finish(op, &back).map(|r| r.value)
    }

    /// CS_ACTUAL now (IRUN while enabled, else 0).
    pub fn cs_actual(&self) -> u8 {
        ((self.read(reg::DRV_STATUS) >> 16) & 0x1F) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmc_spi::Op;

    #[test]
    fn pipelined_jobs_and_faults() {
        let mut c = SimTmc5160::new();
        assert_eq!(c.job(Op::Read { reg: reg::IOIN }), Ok(0x3000_0000));
        assert_eq!(c.job(Op::Read { reg: reg::GSTAT }), Ok(1));
        assert_eq!(
            c.job(Op::Write {
                reg: reg::GSTAT,
                value: 7
            }),
            Ok(7)
        );
        assert_eq!(c.job(Op::Read { reg: reg::GSTAT }), Ok(0));
        assert_eq!(
            c.job(Op::Write {
                reg: reg::IHOLD_IRUN,
                value: 0x0006_1F0A
            }),
            Ok(0x0006_1F0A)
        );
        // Write-only: reads 0.
        assert_eq!(
            c.job(Op::Read {
                reg: reg::IHOLD_IRUN
            }),
            Ok(0)
        );
        c.enabled = true;
        assert_eq!(c.cs_actual(), 31);
        c.fault = SpiFault::CorruptWrites;
        assert_eq!(
            c.job(Op::Write {
                reg: reg::CHOPCONF,
                value: 0x0001_00C3
            }),
            Err(DriverError::BadEcho)
        );
        // Only the write-only current registers corrupted: the mirror
        // check catches them, the read-back registers pass.
        c.fault = SpiFault::CorruptWriteOnly;
        assert_eq!(
            c.job(Op::Write {
                reg: reg::CHOPCONF,
                value: 0x0001_00C3
            }),
            Ok(0x0001_00C3)
        );
        assert_eq!(
            c.job(Op::Write {
                reg: reg::GLOBALSCALER,
                value: 125
            }),
            Err(DriverError::BadEcho)
        );
        // Full scale written as 256: mirrored as 256, kept as 0.
        c.fault = SpiFault::None;
        assert_eq!(
            c.job(Op::Write {
                reg: reg::GLOBALSCALER,
                value: 256
            }),
            Ok(256)
        );
        assert_eq!(c.raw(reg::GLOBALSCALER), 0);
        // MISO held low: a written 256 is not mirrored (a written 0
        // would be: why full scale is written as 256), and IOIN reads 0.
        c.fault = SpiFault::MisoLow;
        assert!(
            c.job(Op::Write {
                reg: reg::GLOBALSCALER,
                value: 256
            })
            .is_err()
        );
        assert_eq!(
            c.job(Op::Write {
                reg: reg::GLOBALSCALER,
                value: 0
            }),
            Ok(0)
        );
        assert_eq!(c.job(Op::Read { reg: reg::IOIN }), Ok(0));
        c.fault = SpiFault::Absent;
        assert_eq!(
            c.job(Op::Read { reg: reg::IOIN }),
            Err(DriverError::NoReply)
        );
        assert_eq!(
            c.job(Op::Write {
                reg: reg::GCONF,
                value: 4
            }),
            Err(DriverError::NoReply)
        );
    }
}
