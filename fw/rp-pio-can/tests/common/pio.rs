// SPDX-License-Identifier: MIT OR Apache-2.0

//! The PIO block, cycle by cycle, from the RP2040 datasheet chapter 3: the
//! instructions and options the programs use, and a panic for anything
//! else.

use rp_pio_can::programs::{PROGRAM, Setup, WORD_BITS, setup};
use rp_pio_can::{RING, Sm};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Default)]
struct Machine {
    enabled: bool,
    pc: u8,
    x: u32,
    y: u32,
    isr: u32,
    isr_count: u32,
    osr: u32,
    /// Bits shifted out; 32 is empty.
    osr_count: u32,
    delay: u8,
    /// An instruction written to `INSTR` that has not completed.
    forced: Option<u16>,
    tx: VecDeque<u32>,
    rx: VecDeque<u32>,
}

pub struct Pio {
    machines: [Machine; 3],
    setups: [Setup; 3],
    flags: u8,
    /// CAN RX behind the input synchroniser.
    rx: bool,
    /// It has fallen: the edge latch.
    pub fallen: bool,
    pub tx: bool,
    pub tx_driven: bool,
    /// The received words, and how many there have been.
    pub ring: Arc<[AtomicU8; RING]>,
    pub written: u32,
    /// PIO cycles until the timer asks for the interrupt.
    timer: Option<i64>,
    /// Words ask for it, and one has.
    on_word: bool,
    word_seen: bool,
    /// Whether a forced instruction leaves the delay of the one before it
    /// running. The datasheet does not say, so the tests try both.
    pub forced_keeps_delay: bool,
    /// Forced instructions that came while the receiver was in one of the
    /// long delays of a bit.
    pub cuts: usize,
}

const SMS: [Sm; 3] = [Sm::Receive, Sm::Transmit, Sm::Acknowledge];

impl Pio {
    pub fn new() -> Self {
        let machine = || Machine {
            osr_count: 32,
            ..Machine::default()
        };
        Self {
            machines: [machine(), machine(), machine()],
            setups: SMS.map(setup),
            flags: 0,
            rx: true,
            fallen: false,
            tx: false,
            tx_driven: false,
            ring: Arc::new([const { AtomicU8::new(0) }; RING]),
            written: 0,
            timer: None,
            on_word: false,
            word_seen: false,
            forced_keeps_delay: false,
            cuts: 0,
        }
    }

    /// The interrupt is pending: the timer asks for it, or a word has.
    pub fn interrupt(&self) -> bool {
        self.timer.is_some_and(|t| t <= 0) || self.word_seen
    }

    /// The handler starts.
    pub fn enter(&mut self) {
        self.word_seen = false;
    }

    /// Ask for an interrupt after so many PIO cycles, or with a word.
    pub fn request(&mut self, timer: Option<i64>, on_word: bool) {
        (self.timer, self.on_word) = (timer, on_word);
    }

    /// What the DMA does with the receiver's words, at once.
    fn move_words(&mut self) {
        while let Some(word) = self.machines[0].rx.pop_front() {
            // The FIFO is not empty for a moment, which the NVIC keeps.
            self.word_seen |= self.on_word;
            assert!(word < 1 << WORD_BITS);
            self.ring[self.written as usize % RING].store(word as u8, Ordering::Relaxed);
            self.written = self.written.wrapping_add(1);
        }
    }

    /// Let the acknowledge machine have counted this many bits more.
    pub fn add_bits(&mut self, bits: u32) {
        let x = &mut self.machines[2].x;
        *x = x.wrapping_sub(bits);
        // The ring goes with it.
        assert_eq!(bits % (WORD_BITS * RING as u32), 0);
        self.written = self.written.wrapping_add(bits / WORD_BITS);
    }

    /// One PIO cycle with this level at CAN RX.
    pub fn cycle(&mut self, rx: bool) {
        self.fallen |= self.rx && !rx;
        self.rx = rx;
        // Flags set in this cycle are seen in the next.
        let mut set = 0;
        for i in 0..3 {
            set |= self.machine_cycle(i);
        }
        self.flags |= set;
        self.move_words();
        self.timer = self.timer.map(|t| t - 1);
    }

    /// A write to `TXFx`.
    pub fn put(&mut self, sm: Sm, word: u32) {
        let i = sm as usize;
        let depth = if self.setups[i].join_tx { 8 } else { 4 };
        let m = &mut self.machines[i];
        assert!(m.tx.len() < depth, "machine {i}: TX FIFO overflow");
        m.tx.push_back(word);
    }

    /// A write to `SMx_INSTR`.
    pub fn exec(&mut self, sm: Sm, instr: u16) {
        let m = &mut self.machines[sm as usize];
        // Only the receiver's wait may be replaced while it stalls.
        assert!(
            m.forced.is_none_or(|f| f == 0x2020),
            "{sm:?}: {instr:04X} replaces {:04X?}",
            m.forced
        );
        m.forced = Some(instr);
        self.cuts += usize::from(sm == Sm::Receive && m.delay > 1 && m.enabled);
        if !self.forced_keeps_delay {
            m.delay = 0;
        }
    }

    /// A change of `FJOIN` and back, and `SM_RESTART`.
    pub fn clear(&mut self, sm: Sm) {
        let m = &mut self.machines[sm as usize];
        m.tx.clear();
        m.rx.clear();
        (m.isr, m.isr_count, m.osr_count, m.delay) = (0, 0, 32, 0);
        m.forced = None;
    }

    pub fn enable(&mut self) {
        for m in &mut self.machines {
            m.enabled = true;
        }
    }

    pub fn pending(&self, sm: Sm) -> usize {
        self.machines[sm as usize].tx.len()
    }

    pub fn address(&self, sm: Sm) -> u8 {
        self.machines[sm as usize].pc
    }

    /// Returns the flags the machine set.
    fn machine_cycle(&mut self, i: usize) -> u8 {
        let s = self.setups[i];
        let rx = self.rx;
        let m = &mut self.machines[i];
        let forced = m.forced.is_some();
        if !forced && !m.enabled {
            return 0;
        }
        if !forced && m.delay > 0 {
            m.delay -= 1;
            m.refill(s);
            return 0;
        }
        let instr = m.forced.unwrap_or_else(|| PROGRAM[usize::from(m.pc)]);
        let mut next = if m.pc == s.wrap_top {
            s.wrap_bottom
        } else {
            m.pc + 1
        };
        if forced {
            next = m.pc;
        }
        let (op, arg) = (instr >> 13, instr & 0xFF);
        let (field, low) = (arg >> 5, arg & 0x1F);
        let count = if low == 0 { 32 } else { u32::from(low) };
        let mut set = 0;
        let mut done = true;
        match op {
            // JMP
            0 => {
                let taken = match field {
                    0 => true,
                    1 => m.x == 0,
                    2 => {
                        m.x = m.x.wrapping_sub(1);
                        m.x != u32::MAX
                    }
                    4 => {
                        m.y = m.y.wrapping_sub(1);
                        m.y != u32::MAX
                    }
                    5 => m.x != m.y,
                    6 => rx,
                    _ => panic!("jmp condition in {instr:04X}"),
                };
                if taken {
                    next = low as u8;
                }
            }
            // WAIT 0 PIN 0, WAIT 1 IRQ n
            1 => match arg {
                0x20 => done = !rx,
                0xC0..=0xC7 => {
                    let bit = 1 << (arg & 7);
                    done = self.flags & bit != 0;
                    self.flags &= !bit;
                }
                _ => panic!("wait in {instr:04X}"),
            },
            // IN
            2 => {
                let v = match field {
                    0 => u32::from(rx),
                    2 => m.y,
                    3 => 0,
                    _ => panic!("in source in {instr:04X}"),
                };
                assert_eq!(count, 1);
                let full = s.autopush.is_some_and(|n| m.isr_count + 1 >= n.into());
                if full && m.rx.len() >= if s.join_rx { 8 } else { 4 } {
                    done = false;
                } else {
                    m.isr = m.isr << 1 | (v & 1);
                    m.isr_count = (m.isr_count + 1).min(32);
                    if full {
                        m.rx.push_back(m.isr);
                        (m.isr, m.isr_count) = (0, 0);
                    }
                }
            }
            // OUT
            3 => {
                assert!(s.autopull);
                if m.osr_count >= 32 {
                    done = false;
                } else {
                    let v = if count == 32 {
                        m.osr
                    } else {
                        m.osr >> (32 - count)
                    };
                    m.osr = m.osr.checked_shl(count).unwrap_or(0);
                    m.osr_count = (m.osr_count + count).min(32);
                    match field {
                        1 => m.x = v,
                        2 => m.y = v,
                        3 => {}
                        6 => (m.isr, m.isr_count) = (v, count),
                        _ => panic!("out destination in {instr:04X}"),
                    }
                }
            }
            // MOV
            5 => {
                let v = match low & 7 {
                    1 => m.x,
                    2 => m.y,
                    3 => 0,
                    6 => m.isr,
                    _ => panic!("mov source in {instr:04X}"),
                };
                let v = match low >> 3 {
                    0 => v,
                    1 => !v,
                    _ => panic!("mov operation in {instr:04X}"),
                };
                match field {
                    0 => self.tx = v & 1 != 0,
                    1 => m.x = v,
                    2 => m.y = v,
                    _ => panic!("mov destination in {instr:04X}"),
                }
            }
            // IRQ SET n
            6 => {
                assert!(arg < 8, "irq in {instr:04X}");
                set = 1 << arg;
            }
            // SET
            7 => match field {
                0 => self.tx = low & 1 != 0,
                1 => m.x = low.into(),
                2 => m.y = low.into(),
                4 => self.tx_driven = low & 1 != 0,
                _ => panic!("set destination in {instr:04X}"),
            },
            _ => panic!("{instr:04X}"),
        }
        if op != 3 || !done || m.osr_count >= 32 {
            m.refill(s);
        }
        if done {
            m.pc = next;
            if forced {
                m.forced = None;
            } else {
                m.delay = (instr >> 8 & 0x1F) as u8;
            }
        }
        set
    }
}

impl Machine {
    fn refill(&mut self, s: Setup) {
        if s.autopull
            && self.osr_count >= 32
            && let Some(w) = self.tx.pop_front()
        {
            (self.osr, self.osr_count) = (w, 0);
        }
    }
}
