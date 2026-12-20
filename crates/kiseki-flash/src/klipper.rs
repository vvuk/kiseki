// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The part of Klipper's serial protocol `ks-fw` uses to recognise a board
//! running Klipper and ask it to reboot into Katapult: the block framing,
//! `identify` (command id 1, the one command every build has) and its
//! compressed data dictionary, and the out-of-band bootloader request of a
//! UART build. Facts: `docs/klipper-interface.md` (written from a separate
//! extraction; Klipper itself was not read).
//!
//! Invariant: nothing here sends a Klipper board anything but `0x7E` sync
//! bytes, `identify` blocks and the 32-byte bootloader string. Any other
//! command id (or a malformed parameter) can shut the board down, and every
//! id other than 0 and 1 depends on the build.

use crate::katapult::client::{Port, SendError};
use crate::katapult::proto::crc16;
use kiseki_time::Clock;
use std::time::Duration;

/// The sync byte that ends every block (and puts the board in sync).
pub const SYNC: u8 = 0x7E;

/// Command id of `identify offset=%u count=%c`.
pub const IDENTIFY: u8 = 1;

/// Response id of `identify_response offset=%u data=%.*s`.
pub const IDENTIFY_RESPONSE: u8 = 0;

/// The chunk of the dictionary asked for per `identify` (as Klipper's host).
pub const CHUNK: u32 = 40;

/// The largest dictionary read (compressed); a larger one is refused.
pub const MAX_DICTIONARY: usize = 64 * 1024;

/// How long one `identify` waits for its reply before it is sent again
/// ([`LOST_RESENDS`]) or the read fails. A reply is a few bytes; at 250000 baud it
/// takes well under a millisecond on the wire.
pub const REPLY_WAIT: Duration = Duration::from_millis(250);

/// Resends of one identify chunk on a NAK, with the sequence it carries.
/// The first chunk is NAKed whenever the board's sequence is not 0; a
/// second NAK follows a resend after a lost reply whose ACK was lost too.
pub const NAK_RESENDS: u8 = 2;

/// Resends of one identify chunk whose reply did not come. Two: a NAK
/// that carries the sequence after the one sent reads as an ACK (the
/// board expected the next sequence), so the first resend after a loss
/// can itself go unanswered.
pub const LOST_RESENDS: u8 = 2;

/// A UART build's bootloader request: these 32 bytes, sent after a `0x7E`
/// (`docs/klipper-interface.md` "Reboot into the bootloader").
pub const BOOTLOADER_REQUEST: [u8; 32] = *b"\x20\x1c\x20Request Serial Bootloader!!\x20\x7e";

/// Klipper's integer encoding: 7 bits per byte, most significant group
/// first, bit 7 on every byte but the last.
pub fn put_vlq(out: &mut Vec<u8>, v: i64) {
    let v = v as i32 as i64; // the protocol's integers are 32-bit
    let mut groups = [0u8; 5];
    let mut n = 1;
    let fits = |lo: i64, hi: i64| (lo..hi).contains(&v);
    if !fits(-(1 << 5), 3 << 5) {
        n = if fits(-(1 << 12), 3 << 12) {
            2
        } else if fits(-(1 << 19), 3 << 19) {
            3
        } else if fits(-(1 << 26), 3 << 26) {
            4
        } else {
            5
        };
    }
    for (i, g) in groups.iter_mut().take(n).enumerate() {
        let shift = 7 * (n - 1 - i);
        *g = ((v >> shift) & 0x7F) as u8;
        if i + 1 < n {
            *g |= 0x80;
        }
    }
    out.extend_from_slice(&groups[..n]);
}

/// Read one integer at `*pos` (advanced). `None`: it runs past `b`.
pub fn get_vlq(b: &[u8], pos: &mut usize) -> Option<i64> {
    let first = *b.get(*pos)?;
    let mut v: i64 = i64::from(first & 0x7F);
    if first & 0x60 == 0x60 {
        v |= -0x20; // negative: sign-extend
    }
    let mut c = first;
    *pos += 1;
    let mut n = 1;
    while c & 0x80 != 0 {
        c = *b.get(*pos)?;
        *pos += 1;
        n += 1;
        if n > 5 {
            return None;
        }
        v = (v << 7) | i64::from(c & 0x7F);
    }
    Some(v as i32 as i64)
}

/// One block: length, `0x10 | seq`, payload, CRC (high byte first), `0x7E`.
pub fn block(seq: u8, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(payload.len() + 5);
    b.push((payload.len() + 5) as u8);
    b.push(0x10 | (seq & 0x0F));
    b.extend_from_slice(payload);
    let c = crc16(&b);
    b.extend_from_slice(&c.to_be_bytes());
    b.push(SYNC);
    b
}

/// `identify offset=<offset> count=<count>` with sequence `seq`.
pub fn identify_block(seq: u8, offset: u32, count: u32) -> Vec<u8> {
    let mut p = vec![IDENTIFY];
    put_vlq(&mut p, i64::from(offset));
    put_vlq(&mut p, i64::from(count));
    block(seq, &p)
}

/// A block received: the sequence it carries (the board's next expected
/// one) and its payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The low nibble of the sequence byte.
    pub seq: u8,
    /// The payload (empty: an ACK or NAK).
    pub payload: Vec<u8>,
}

/// The blocks in a byte stream, with Klipper's resynchronisation: a `0x7E`
/// at the head is dropped, anything that is not a valid block is dropped up
/// to and including the next `0x7E`.
#[derive(Default)]
pub struct Deframer {
    buf: Vec<u8>,
    /// Bytes dropped as not part of a valid block.
    pub dropped: usize,
}

impl Deframer {
    /// Add received bytes.
    pub fn push(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    fn drop_to_sync(&mut self) {
        let n = self
            .buf
            .iter()
            .position(|&b| b == SYNC)
            .map_or(self.buf.len(), |i| i + 1);
        self.dropped += n;
        self.buf.drain(..n);
    }

    /// The next valid block, if a whole one has arrived.
    pub fn next_block(&mut self) -> Option<Block> {
        loop {
            match self.buf.first() {
                None => return None,
                Some(&SYNC) => {
                    self.buf.remove(0);
                    continue;
                }
                Some(&len) => {
                    let len = usize::from(len);
                    if !(5..=64).contains(&len) {
                        self.drop_to_sync();
                        continue;
                    }
                    if self.buf.len() < len {
                        return None;
                    }
                    let b = &self.buf[..len];
                    let crc = u16::from_be_bytes([b[len - 3], b[len - 2]]);
                    if b[1] & 0xF0 != 0x10 || b[len - 1] != SYNC || crc16(&b[..len - 3]) != crc {
                        self.drop_to_sync();
                        continue;
                    }
                    let blk = Block {
                        seq: b[1] & 0x0F,
                        payload: b[2..len - 3].to_vec(),
                    };
                    self.buf.drain(..len);
                    return Some(blk);
                }
            }
        }
    }
}

/// An `identify_response` payload: its offset and data. `None`: another
/// message, or a malformed one.
pub fn identify_response(payload: &[u8]) -> Option<(u32, Vec<u8>)> {
    let mut pos = 0;
    if get_vlq(payload, &mut pos)? != i64::from(IDENTIFY_RESPONSE) {
        return None;
    }
    let offset = u32::try_from(get_vlq(payload, &mut pos)?).ok()?;
    let n = usize::from(*payload.get(pos)?);
    let data = payload.get(pos + 1..pos + 1 + n)?;
    Some((offset, data.to_vec()))
}

/// What the data dictionary says, of the fields `ks-fw` checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dictionary {
    /// `app` (`"Klipper"`; older builds have none).
    pub app: Option<String>,
    /// `version`.
    pub version: Option<String>,
    /// `config.MCU`: the chip family (`stm32g0b1xx`).
    pub mcu: Option<String>,
    /// `config.SERIAL_BAUD` (UART builds only).
    pub serial_baud: Option<u64>,
}

impl Dictionary {
    /// The dictionary from its zlib stream (JSON inside).
    pub fn parse(zlib: &[u8]) -> Result<Dictionary, String> {
        let json =
            miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(zlib, 4 * MAX_DICTIONARY)
                .map_err(|e| format!("its dictionary does not inflate ({:?})", e.status))?;
        let v: serde_json::Value = serde_json::from_slice(&json)
            .map_err(|e| format!("its dictionary is not JSON ({e})"))?;
        let s = |v: Option<&serde_json::Value>| v.and_then(|x| x.as_str()).map(String::from);
        let config = v.get("config");
        let baud = config.and_then(|c| c.get("SERIAL_BAUD")).and_then(|b| {
            b.as_u64()
                .or_else(|| b.as_str().and_then(|s| s.trim().parse().ok()))
        });
        Ok(Dictionary {
            app: s(v.get("app")),
            version: s(v.get("version")),
            mcu: s(config.and_then(|c| c.get("MCU"))),
            serial_baud: baud,
        })
    }
}

/// Why [`identify`] did not give a dictionary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentifyError {
    /// No valid Klipper block arrived: not Klipper (or not at this rate).
    NoAnswer,
    /// Klipper blocks arrived, but the dictionary could not be read.
    Broken(String),
    /// The link failed.
    Link(String),
}

impl std::fmt::Display for IdentifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IdentifyError::NoAnswer => f.write_str("no Klipper block arrived"),
            IdentifyError::Broken(e) => write!(f, "it answers as Klipper, but {e}"),
            IdentifyError::Link(e) => write!(f, "the link failed ({e})"),
        }
    }
}

fn send(port: &mut dyn Port, b: &[u8]) -> Result<(), IdentifyError> {
    match port.send(b, REPLY_WAIT) {
        Ok(()) | Err(SendError::Timeout) => Ok(()),
        Err(SendError::Link(e)) => Err(IdentifyError::Link(e)),
    }
}

/// Read the board's data dictionary with `identify` blocks only: a `0x7E`,
/// then `identify offset=N count=40` from sequence 0, until an empty reply.
/// A chunk is resent with the sequence a NAK carries (the board keeps its
/// sequence across connections), at most [`NAK_RESENDS`] times, and again
/// when its reply does not come within [`REPLY_WAIT`] (lost or corrupt;
/// with the sequence of an ACK that came without it), at most
/// [`LOST_RESENDS`] times. No valid block after the first such resend:
/// [`IdentifyError::NoAnswer`]. Bounded by
/// `budget` and [`MAX_DICTIONARY`].
pub fn identify(
    port: &mut dyn Port,
    clock: &Clock,
    budget: Duration,
) -> Result<Dictionary, IdentifyError> {
    let deadline = clock.now() + budget;
    let mut rx = Deframer::default();
    let mut seq: u8 = 0;
    let mut data: Vec<u8> = Vec::new();
    let mut klipper = false;
    send(port, &[SYNC])?;
    'chunks: loop {
        let offset = data.len() as u32;
        // Resends of this chunk: one per NAK, at most [`NAK_RESENDS`] (the
        // first chunk is always NAKed when the board's sequence is not 0),
        // and one per reply that did not arrive (lost or corrupt), at most
        // [`LOST_RESENDS`]. A board that sent no valid block at all is
        // asked once more before it counts as not Klipper.
        let mut naks = 0u8;
        let mut lost = 0u8;
        // An ACK without its response (the response lost): the board has
        // moved on to this sequence.
        let mut acked: Option<u8> = None;
        send(port, &identify_block(seq, offset, CHUNK))?;
        let mut wait_end = clock.now() + REPLY_WAIT;
        loop {
            while let Some(b) = rx.next_block() {
                klipper = true;
                if b.payload.is_empty() {
                    // An ACK carries seq + 1, and the previous chunk's ACK
                    // (arriving late) the sequence just sent; anything else
                    // is a NAK with the sequence the board expects: resent
                    // once with it. A NAK that looks like an ACK (the board
                    // expects seq + 1) gets no response: the timeout below
                    // resends with that sequence.
                    if b.seq == seq {
                        continue;
                    }
                    if b.seq != (seq + 1) & 0x0F {
                        if naks >= NAK_RESENDS {
                            return Err(IdentifyError::Broken(format!(
                                "it refuses identify at offset {offset} again (NAK, expects sequence {})",
                                b.seq
                            )));
                        }
                        naks += 1;
                        seq = b.seq;
                        send(port, &identify_block(seq, offset, CHUNK))?;
                        wait_end = clock.now() + REPLY_WAIT;
                    } else {
                        acked = Some(b.seq);
                    }
                    continue;
                }
                match identify_response(&b.payload) {
                    Some((off, d)) if off == offset => {
                        seq = b.seq;
                        if d.is_empty() {
                            break 'chunks;
                        }
                        data.extend_from_slice(&d);
                        if data.len() > MAX_DICTIONARY {
                            return Err(IdentifyError::Broken(format!(
                                "its dictionary is larger than {MAX_DICTIONARY} bytes"
                            )));
                        }
                        continue 'chunks;
                    }
                    _ => {}
                }
            }
            let now = clock.now();
            if now >= deadline {
                return Err(if klipper {
                    IdentifyError::Broken(format!(
                        "the dictionary was not read within {} s",
                        budget.as_secs()
                    ))
                } else {
                    IdentifyError::NoAnswer
                });
            }
            if now >= wait_end {
                if !klipper && lost >= 1 {
                    return Err(IdentifyError::NoAnswer);
                }
                if lost >= LOST_RESENDS {
                    return Err(IdentifyError::Broken(format!(
                        "no reply to identify at offset {offset}"
                    )));
                }
                lost += 1;
                seq = acked.take().unwrap_or(seq);
                send(port, &identify_block(seq, offset, CHUNK))?;
                wait_end = now + REPLY_WAIT;
                continue;
            }
            let mut buf = [0u8; 256];
            let n = port
                .recv(&mut buf, wait_end.min(deadline) - now)
                .map_err(IdentifyError::Link)?;
            rx.push(&buf[..n]);
        }
    }
    Dictionary::parse(&data).map_err(IdentifyError::Broken)
}

/// The ROM loaders a Klipper board without Katapult reboots into, by USB
/// id, with how they are named.
pub const ROM_LOADERS: &[(&str, &str)] = &[
    ("0483:df11", "STM32 ROM USB DFU"),
    ("2e8a:0003", "RP2040 ROM USB boot"),
];

/// Add the ROM loaders seen on USB now to `seen` (each once).
pub(crate) fn note_rom_loaders(env: &dyn crate::env::Env, seen: &mut Vec<String>) {
    for r in env.rom_loaders() {
        if !seen.contains(&r) {
            seen.push(r);
        }
    }
}

/// The help and detail lines when Katapult does not answer after a Klipper
/// board (or another firmware) was asked to reboot into it: it may sit in
/// its ROM loader now, where some boards power a heater. `seen`: ROM loader
/// devices seen on USB meanwhile (`<vid:pid> <name> on <usb path>`).
pub fn no_katapult_lines(seen: &[String], klipper: bool) -> Vec<String> {
    let mut v = vec![
        format!(
            "{}Without Katapult (or with Katapult at another rate or application offset) a Klipper board is now in its \
             ROM loader (STM32: USB DFU; F1/F4: a HID or stm32duino bootloader; RP2040: USB boot), where some boards \
             power a heater output",
            if klipper {
                "The board left Klipper. "
            } else {
                ""
            }
        ),
        "Switch the board's power off now. After power-on it runs its firmware again".to_string(),
    ];
    if !seen.is_empty() {
        v.push(format!("seen on USB: {}", seen.join(", ")));
    }
    v
}

/// `m` with the lines of [`no_katapult_lines`]: every failure after a board
/// that did not answer as Kiseki was asked to leave its firmware (the USB
/// touch, Klipper's request, the CAN reboot) and Katapult has not been
/// found (the wait ran out, was interrupted, or its link failed). Such a
/// failure never says the old image is intact: the board may sit in its
/// ROM loader.
pub(crate) fn not_in_katapult(
    m: kiseki_term::Message,
    seen: &[String],
    klipper: bool,
) -> kiseki_term::Message {
    no_katapult_lines(seen, klipper)
        .into_iter()
        .fold(m, |m, l| m.detail(l))
}

/// Ask the port `shown` Klipper's `identify` at `baud` (the port opened
/// exclusively for it and closed again) and check the dictionary against
/// the plan: `app` must be `Klipper`, `config.MCU` must name the board
/// file's chip ([`crate::katflow::mcu_matches`]), and on a UART
/// (`uart_baud`) `config.SERIAL_BAUD` must be the baud in use. `Ok(None)`:
/// no Klipper block arrived (not Klipper, or not at this rate). Every
/// refusal comes before anything that changes the board: only `identify`
/// was sent.
pub(crate) fn ask_identify(
    p: &crate::FlashPlan,
    env: &mut dyn crate::env::Env,
    name: &str,
    shown: &str,
    baud: u32,
    uart_baud: Option<u32>,
) -> Result<Option<Dictionary>, crate::Failure> {
    use crate::Failure;
    use kiseki_term::Message;
    let mut port = env.open_klipper(shown, baud).map_err(|e| {
        if crate::flow::held_by_another(&e) {
            klipper_host_holds(name, shown, &e)
        } else {
            Failure::refused(format!("{name}: {e}: nothing was sent"))
        }
    })?;
    let clock = env.clock();
    let r = identify(&mut port, &clock, p.timeouts.bootloader);
    drop(port);
    let d = match r {
        Ok(d) => d,
        Err(IdentifyError::NoAnswer) => return Ok(None),
        Err(e) => {
            return Err(Failure::refused(
                Message::error(format!(
                    "{name}: {shown} at {baud} baud: {e}: nothing was sent but Klipper's identify"
                ))
                .help("enter Katapult by hand (a double press of reset, or its button) and name it with --port"),
            ));
        }
    };
    let t = &p.target;
    if d.app.as_deref() != Some("Klipper") {
        return Err(Failure::refused(
            Message::error(format!(
                "{name}: {shown} answers Klipper's identify, but its dictionary says app {} (an older Klipper build has none): \
                 it is not taken as Klipper, nothing was sent but identify",
                d.app.as_deref().map_or("(none)".into(), |a| format!("`{a}`"))
            ))
            .help("enter Katapult by hand (a double press of reset, or its button) and name it with --port"),
        ));
    }
    let mcu = d.mcu.clone().unwrap_or_default();
    if !crate::katflow::mcu_matches(&t.chip, &mcu) {
        return Err(Failure::refused(format!(
            "{name}: Klipper on {shown} reports MCU `{mcu}`, the board file says {}: another board on this port? Nothing was \
             sent but identify",
            t.chip
        )));
    }
    if let Some(b) = uart_baud
        && d.serial_baud != Some(u64::from(b))
    {
        return Err(Failure::refused(format!(
            "{name}: Klipper on {shown} reports SERIAL_BAUD {}, the baud in use is {b}: nothing was sent but identify",
            d.serial_baud.map_or("(none)".into(), |s| s.to_string())
        )));
    }
    Ok(Some(d))
}

/// The refusal of a port held by another process, which is how a running
/// Klipper host shows (it opens its port exclusively).
pub(crate) fn klipper_host_holds(name: &str, shown: &str, e: &str) -> crate::Failure {
    crate::Failure::refused(
        kiseki_term::Message::error(format!(
            "{name}: a Klipper host (or another program) holds {shown}: stop it; nothing was sent ({e})"
        ))
        .help("sudo systemctl stop klipper (or the program that uses the port), then run this again"),
    )
}

/// The lines before the question for a board found running Klipper:
/// what it is, that it is reset whatever it does, that no Klipper host may
/// run, and that Katapult must be installed (else the ROM loader).
pub(crate) fn confirm_lines(
    p: &crate::FlashPlan,
    shown: &str,
    d: &Dictionary,
    how: &str,
    katapult_at: &str,
) -> Vec<String> {
    vec![
        format!(
            "{shown} runs Klipper {} (MCU `{}`) on board {}: it is reset into Katapult by {how}, whatever it is doing \
             (heaters off, motors released)",
            d.version.as_deref().unwrap_or("(no version)"),
            d.mcu.as_deref().unwrap_or(""),
            p.target.board
        ),
        "No Klipper host may run for this board: stop it first".into(),
        rom_loader_warning(p, katapult_at),
    ]
}

/// The line before the question that Katapult must be installed: a
/// Klipper board without it reboots into its ROM loader. `katapult_at`
/// follows the application start (a UART's rate).
pub(crate) fn rom_loader_warning(p: &crate::FlashPlan, katapult_at: &str) -> String {
    format!(
        "Katapult must be installed on it, its application starting at {:#010x}{katapult_at}: without it a board running Klipper \
         reboots into its ROM loader (STM32: USB DFU; F1/F4: a HID or stm32duino bootloader; RP2040: USB boot), and on some \
         boards that mode powers a heater",
        p.target.app_start
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frames the extraction computed (`docs/klipper-interface.md`).
    #[test]
    fn encoder_matches_the_computed_frames() {
        assert_eq!(
            identify_block(0, 0, 40),
            [0x08, 0x10, 0x01, 0x00, 0x28, 0x5E, 0x9F, 0x7E]
        );
        assert_eq!(
            identify_block(1, 0, 40),
            [0x08, 0x11, 0x01, 0x00, 0x28, 0x42, 0x24, 0x7E]
        );
        assert_eq!(block(1, &[]), [0x05, 0x11, 0x8F, 0x08, 0x7E]);
        assert_eq!(BOOTLOADER_REQUEST.len(), 32);
        assert_eq!(&BOOTLOADER_REQUEST[3..30], b"Request Serial Bootloader!!");
    }

    #[test]
    fn integers_round_trip_with_the_documented_lengths() {
        for (v, want) in [
            (0i64, &[0x00u8][..]),
            (40, &[0x28]),
            (95, &[0x5F]),
            (96, &[0x80, 0x60]),
            (-1, &[0x7F]),
            (128, &[0x81, 0x00]),
            (300, &[0x82, 0x2C]),
        ] {
            let mut b = Vec::new();
            put_vlq(&mut b, v);
            assert_eq!(b, want, "{v}");
            let mut pos = 0;
            assert_eq!(get_vlq(&b, &mut pos), Some(v));
            assert_eq!(pos, b.len());
        }
        for v in [
            -32i64,
            -33,
            12287,
            12288,
            -4096,
            -4097,
            65535,
            1 << 20,
            -(1 << 25),
            i32::MAX as i64,
        ] {
            let mut b = Vec::new();
            put_vlq(&mut b, v);
            let mut pos = 0;
            assert_eq!(get_vlq(&b, &mut pos), Some(v), "{v}: {b:x?}");
        }
    }

    #[test]
    fn the_deframer_resyncs() {
        let mut d = Deframer::default();
        let ack = block(1, &[]);
        let mut s = vec![0x7E, 0x7E, 0x03, 0x44, 0x7E];
        s.extend_from_slice(&ack);
        let mut bad = block(2, &[1, 2, 3]);
        bad[3] ^= 0xFF;
        s.extend_from_slice(&bad);
        s.extend_from_slice(&block(3, &[9]));
        d.push(&s[..7]);
        assert_eq!(d.next_block(), None);
        d.push(&s[7..]);
        assert_eq!(d.next_block().map(|b| b.seq), Some(1));
        assert_eq!(
            d.next_block(),
            Some(Block {
                seq: 3,
                payload: vec![9]
            })
        );
        assert_eq!(d.next_block(), None);
    }

    #[test]
    fn a_dictionary_is_read_from_zlib_json() {
        let json = br#"{"app":"Klipper","version":"v0.12.0-1","config":{"MCU":"stm32g0b1xx","SERIAL_BAUD":250000},"commands":{}}"#;
        let z = miniz_oxide::deflate::compress_to_vec_zlib(json, 9);
        let d = Dictionary::parse(&z).unwrap_or_default();
        assert_eq!(d.app.as_deref(), Some("Klipper"));
        assert_eq!(d.mcu.as_deref(), Some("stm32g0b1xx"));
        assert_eq!(d.serial_baud, Some(250_000));
        assert!(Dictionary::parse(b"not zlib").is_err());
    }
}
