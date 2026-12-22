// SPDX-License-Identifier: MIT OR Apache-2.0

//! A conventional CAN controller: 16 time quanta per bit, the sample point
//! after 12, hard synchronisation at a start of frame and resynchronisation
//! by at most 4 quanta elsewhere. It acknowledges, signals errors at the bit
//! the standard gives, and never becomes passive.

use super::frames::{Parsed, parse, raw};
use rp_pio_can::Frame;
use std::collections::VecDeque;

const QUANTA: i32 = 16;
const SAMPLE: i32 = 12;
const JUMP: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Bits of free bus still to see.
    Join(u8),
    Idle,
    Body,
    Delimiter,
    Ack,
    AckDelimiter,
    End(u8),
    Intermission(u8),
    /// Sending an error or overload flag, bits left.
    Flag(u8),
    FlagTail,
    ErrorDelimiter(u8),
}

pub struct Reference {
    pub outbox: VecDeque<Frame>,
    pub received: Vec<Frame>,
    pub sent: usize,
    pub errors: Vec<&'static str>,
    pub lost: usize,
    pub overloads: usize,
    pub acknowledges: bool,
    state: State,
    phase: i32,
    level: bool,
    sampled: bool,
    synchronised: bool,
    last_sample: bool,
    /// The level driven now.
    pub out: bool,
    raw: Vec<u8>,
    frame: Option<(Frame, bool)>,
    /// The raw bits of the frame being sent, and how many arbitrate.
    sending: Option<(Vec<u8>, usize)>,
    ack_next: bool,
}

impl Reference {
    pub fn new() -> Self {
        Self {
            outbox: VecDeque::new(),
            received: Vec::new(),
            sent: 0,
            errors: Vec::new(),
            lost: 0,
            overloads: 0,
            acknowledges: true,
            state: State::Join(11),
            phase: 0,
            level: true,
            sampled: false,
            synchronised: false,
            last_sample: true,
            out: true,
            raw: Vec::new(),
            frame: None,
            sending: None,
            ack_next: false,
        }
    }

    pub const QUANTA: i64 = QUANTA as i64;

    /// One time quantum with this level at the receiver.
    pub fn quantum(&mut self, level: bool) {
        let fell = self.level && !level && self.last_sample && !self.synchronised;
        self.level = level;
        if fell {
            self.synchronised = true;
            if matches!(self.state, State::Idle | State::Intermission(2)) {
                if self.sending.is_none() {
                    self.next_bit(true);
                    self.phase = 0;
                }
            } else {
                let early = self.phase - QUANTA;
                if self.phase <= SAMPLE {
                    // Late; a transmitter does not follow its own edges.
                    if self.out {
                        self.phase -= self.phase.min(JUMP);
                    }
                } else if -early <= JUMP {
                    self.next_bit(false);
                    self.phase = 0;
                } else {
                    self.phase += JUMP;
                }
            }
        }
        if self.phase == SAMPLE && !self.sampled {
            self.sampled = true;
            self.synchronised = false;
            self.last_sample = level;
            self.sample(level);
        }
        self.phase += 1;
        if self.phase >= QUANTA {
            self.phase = 0;
            self.next_bit(false);
        }
    }

    fn next_bit(&mut self, joining: bool) {
        self.sampled = false;
        if self.state == State::Idle
            && !joining
            && self.sending.is_none()
            && let Some(f) = self.outbox.front()
        {
            self.sending = Some(raw(f));
            self.raw.clear();
        }
        self.out = match self.state {
            State::Flag(_) => false,
            State::Ack => !std::mem::take(&mut self.ack_next),
            _ => match &self.sending {
                Some((bits, _)) => bits.get(self.raw.len()).is_none_or(|b| *b == 1),
                None => true,
            },
        };
    }

    fn error(&mut self, what: &'static str) {
        self.errors.push(what);
        self.flag();
    }

    fn flag(&mut self) {
        self.sending = None;
        self.state = State::Flag(6);
    }

    fn sample(&mut self, bit: bool) {
        match self.state {
            State::Join(n) => {
                self.state = match (bit, n) {
                    (true, 1) => State::Idle,
                    (true, n) => State::Join(n - 1),
                    (false, _) => State::Join(11),
                };
            }
            State::Idle | State::Intermission(2) if !bit => {
                self.raw = vec![0];
                self.frame = None;
                self.state = State::Body;
            }
            State::Idle => {
                if self.sending.is_some() {
                    self.error("bit");
                }
            }
            State::Body => self.body(bit),
            State::Delimiter => {
                if !bit {
                    return self.error("form");
                }
                self.ack_next =
                    self.acknowledges && self.sending.is_none() && self.frame.unwrap().1;
                self.state = State::Ack;
            }
            State::Ack => {
                if bit && self.sending.is_some() {
                    return self.error("ack");
                }
                self.state = State::AckDelimiter;
            }
            State::AckDelimiter => {
                if !bit {
                    return self.error("form");
                }
                if !self.frame.unwrap().1 {
                    return self.error("crc");
                }
                self.state = State::End(0);
            }
            State::End(n) => {
                let sending = self.sending.is_some();
                if n == 5 && bit && !sending {
                    self.received.push(self.frame.unwrap().0);
                }
                self.state = match (bit, n) {
                    (true, 6) => State::Intermission(0),
                    (true, _) => State::End(n + 1),
                    (false, 6) if !sending => {
                        self.overloads += 1;
                        return self.flag();
                    }
                    (false, _) => return self.error("form"),
                };
                if n == 6 && sending {
                    self.sending = None;
                    self.outbox.pop_front();
                    self.sent += 1;
                }
            }
            State::Intermission(n) => {
                if !bit {
                    self.overloads += 1;
                    return self.flag();
                }
                self.state = if n == 2 {
                    State::Idle
                } else {
                    State::Intermission(n + 1)
                };
            }
            State::Flag(n) => {
                self.state = if n > 1 {
                    State::Flag(n - 1)
                } else {
                    State::FlagTail
                };
            }
            State::FlagTail => {
                if bit {
                    self.state = State::ErrorDelimiter(1);
                }
            }
            State::ErrorDelimiter(n) => {
                self.state = match (bit, n) {
                    (true, 7) => State::Intermission(0),
                    (true, _) => State::ErrorDelimiter(n + 1),
                    (false, 7) => {
                        self.overloads += 1;
                        return self.flag();
                    }
                    (false, _) => return self.error("form"),
                };
            }
        }
    }

    fn body(&mut self, bit: bool) {
        let n = self.raw.len();
        self.raw.push(bit.into());
        let parsed = parse(&self.raw);
        if let Some((bits, arbitrate)) = &self.sending {
            let sent = bits[n] == 1;
            if sent && !bit && n < *arbitrate && !matches!(parsed, Parsed::StuffError) {
                self.sending = None;
                self.lost += 1;
            } else if sent != bit {
                return self.error("bit");
            }
        }
        match parsed {
            Parsed::More => {}
            Parsed::StuffError => self.error("stuff"),
            Parsed::Whole(f, good) => {
                self.frame = Some((f, good));
                self.state = State::Delimiter;
            }
        }
    }
}
