// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Device identity and the stable identify message.
//!
//! # The stable part of the wire
//!
//! A host must be able to tell *which* device it reached and *that* its
//! firmware is incompatible even when the schema hashes differ. So one
//! exchange never changes, whatever else does:
//!
//! * the message header format ([`crate::Header`]: discriminant byte, 1-byte
//!   key, sequence number),
//! * the request: key `0x01` ([`crate::Identify`]) with an empty body,
//! * the response: key `0x01` with an [`Identity`] body, whose five fields
//!   keep their order and postcard encoding forever. Later protocol versions
//!   may only *append* fields; a host decodes the prefix it knows and
//!   ignores the rest ([`decode_identity`]).
//!
//! The first appended field is the image id ([`ImageId`], K-475): 4
//! fixed bytes, the whole room the identify reply has left in
//! [`crate::MIN_LINK_MESSAGE`] ([`IDENTITY_EXTENSION_BUDGET`]). A host
//! reads it when it is there and takes [`ImageId::NONE`] when an older
//! device sends none.
//!
//! Two more exchanges are frozen beside identify (user decision
//! 2026-12-16, K-924), so `ks-fw flash` can send a board on any schema to
//! its bootloader:
//!
//! * the bootloader request: key `0x1e` ([`crate::BootloaderEnterEp`]),
//!   request [`crate::BootloaderEnter`] (`magic: u32`), response
//!   [`crate::BootloaderResult`] (`Result<BootloaderAck, BootloaderError>`);
//!   [`crate::BootloaderKind`] and [`crate::BootloaderError`] may only gain
//!   variants at their end. Unchanged since 2026-12-03, so every image
//!   since then speaks it.
//! * the chip id: key `0x1d` ([`crate::ChipIdEp`]), empty request,
//!   response [`ChipId`] (`uid_hash: u64`), appendable like the identify
//!   reply ([`decode_chip_id`]). Firmware older than it answers the
//!   unknown-key error.
//!
//! Everything else (capabilities, link kind, every other endpoint) is read
//! with [`crate::Describe`] only after the schema hash matched.
//!
//! # Device id
//!
//! A short, typeable, stable name: 1..=[`DEVICE_ID_MAX`] characters from
//! `a-z`, `0-9` and `-`, not starting or ending with `-`. By default the
//! firmware derives it from the MCU unique id ([`derive_device_id`]: 12
//! base-32 characters, 60 bits of a hash of the UID); a build can override
//! it (`device-id`). The same string is the USB serial number, so
//! `/dev/serial/by-id/usb-Kiseki_Kiseki_device_<id>-if00` shows it, and it
//! names CAN devices in the printer config.
//!
//! A build can also give a prefix and ask for a chip suffix
//! (`device-id-suffix "chip"`): the id is then `<prefix>-xxxx`, `xxxx`
//! the first four hex digits of the chip's Katapult CAN UUID
//! ([`chip_suffixed_id`]), so identical boards (a toolchanger's tools) run
//! one image and still report distinct ids.
//!
//! Collisions of derived ids: 60 random-looking bits; for `n` devices the
//! chance that any two share an id is about `n² / 2^61` (1e-15 for 50
//! devices). STM32 UIDs are distinct per chip but highly structured (lot,
//! wafer, x/y), which is why they are hashed rather than truncated.

use postcard_schema::Schema;
use postcard_schema::schema::{DataModelType, NamedType};
use serde::{Deserialize, Serialize};

/// Longest device id, in bytes.
pub const DEVICE_ID_MAX: usize = 20;
/// Longest firmware version string, in bytes.
pub const FIRMWARE_MAX: usize = 12;
/// Length of a derived (UID-based) device id.
pub const DERIVED_ID_LEN: usize = 12;
/// Largest encoded identify response (header + [`Identity`] with every
/// field at its maximum): fits [`crate::MIN_LINK_MESSAGE`].
pub const IDENTITY_MAX_MESSAGE: usize = crate::MIN_LINK_MESSAGE;

/// A short string of at most `N` bytes (`N` <= 255), encoded like `str`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShortStr<const N: usize> {
    len: u8,
    buf: [u8; N],
}

impl<const N: usize> ShortStr<N> {
    /// `None` if longer than `N` bytes.
    pub fn new(s: &str) -> Option<Self> {
        Self::from_bytes(s.as_bytes())
    }

    /// From UTF-8 bytes; `None` if longer than `N` or not UTF-8.
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        core::str::from_utf8(b).ok()?;
        let len = u8::try_from(b.len())
            .ok()
            .filter(|&l| usize::from(l) <= N)?;
        let mut buf = [0u8; N];
        buf.get_mut(..b.len())?.copy_from_slice(b);
        Some(Self { len, buf })
    }

    /// The string.
    pub fn as_str(&self) -> &str {
        let b = self.buf.get(..usize::from(self.len)).unwrap_or(&[]);
        core::str::from_utf8(b).unwrap_or("")
    }
}

impl<const N: usize> Default for ShortStr<N> {
    fn default() -> Self {
        Self {
            len: 0,
            buf: [0; N],
        }
    }
}

impl<const N: usize> core::fmt::Debug for ShortStr<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> core::fmt::Display for ShortStr<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<const N: usize> Serialize for ShortStr<N> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de, const N: usize> Deserialize<'de> for ShortStr<N> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<const N: usize>;
        impl<const N: usize> serde::de::Visitor<'_> for V<N> {
            type Value = ShortStr<N>;
            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                write!(f, "a string of at most {N} bytes")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                ShortStr::new(v).ok_or_else(|| E::custom("string too long"))
            }
        }
        d.deserialize_str(V::<N>)
    }
}

impl<const N: usize> Schema for ShortStr<N> {
    const SCHEMA: &'static NamedType = &NamedType {
        name: "ShortStr",
        ty: &DataModelType::String,
    };
}

/// A device id (see the module docs). The type does not enforce the
/// charset (a device may send anything); [`is_valid_device_id`] does.
pub type DeviceId = ShortStr<DEVICE_ID_MAX>;
/// Firmware version string (crate version of the firmware image).
pub type FirmwareVersion = ShortStr<FIRMWARE_MAX>;

/// Why a device id is not acceptable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceIdError {
    /// Empty.
    Empty,
    /// Longer than [`DEVICE_ID_MAX`].
    TooLong,
    /// A character outside `a-z`, `0-9`, `-`.
    BadChar,
    /// Starts or ends with `-`.
    Dash,
}

impl core::fmt::Display for DeviceIdError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            DeviceIdError::Empty => "device id is empty",
            DeviceIdError::TooLong => "device id is longer than 20 characters",
            DeviceIdError::BadChar => "device id may only contain a-z, 0-9 and -",
            DeviceIdError::Dash => "device id may not start or end with -",
        })
    }
}

/// Check a device id string (`const`: usable in a firmware build script and
/// in a `const` assertion).
pub const fn check_device_id(b: &[u8]) -> Result<(), DeviceIdError> {
    if b.is_empty() {
        return Err(DeviceIdError::Empty);
    }
    if b.len() > DEVICE_ID_MAX {
        return Err(DeviceIdError::TooLong);
    }
    if b[0] == b'-' || b[b.len() - 1] == b'-' {
        return Err(DeviceIdError::Dash);
    }
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') {
            return Err(DeviceIdError::BadChar);
        }
        i += 1;
    }
    Ok(())
}

/// Whether `s` is a valid device id.
pub fn is_valid_device_id(s: &str) -> bool {
    check_device_id(s.as_bytes()).is_ok()
}

/// A valid device id from `s`.
pub fn parse_device_id(s: &str) -> Result<DeviceId, DeviceIdError> {
    check_device_id(s.as_bytes())?;
    DeviceId::new(s).ok_or(DeviceIdError::TooLong)
}

/// Base-32 alphabet of derived ids: digits and lowercase letters without
/// `i`, `l`, `o`, `u` (Crockford's set), so ids read back unambiguously.
pub const ID_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// 64-bit hash used for ids and discovery keys: FNV-1a-64 followed by the
/// SplitMix64 finaliser (FNV alone mixes the last bytes poorly).
pub const fn hash64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/// Seed of [`fasthash64`] for the chip-id hash ([`uid_hash`]): the one
/// Katapult uses for its CAN UUID (user-provided description,
/// 2026-12-02, `docs/katapult-interface.md` "fasthash64").
pub const UID_HASH_SEED: u64 = 0xA162_31A7;

/// fasthash64 (Zilong Tan's fast-hash) of `buf` with `seed`, written from
/// the user-provided description of 2026-12-02 (`docs/katapult-interface.md`
/// "fasthash64"): each complete 8-byte chunk read little-endian, a 1..7
/// byte tail zero-extended little-endian, the length folded into the start
/// value. All arithmetic wraps modulo 2^64.
pub const fn fasthash64(buf: &[u8], seed: u64) -> u64 {
    const M: u64 = 0x8803_55F2_1E6D_1965;
    const fn mix(mut h: u64) -> u64 {
        h ^= h >> 23;
        h = h.wrapping_mul(0x2127_599B_F432_5C37);
        h ^ (h >> 47)
    }
    let len = buf.len();
    let mut h = seed ^ (len as u64).wrapping_mul(M);
    let mut i = 0;
    while i + 8 <= len {
        let mut v: u64 = 0;
        let mut k = 0;
        while k < 8 {
            v |= (buf[i + k] as u64) << (8 * k);
            k += 1;
        }
        h ^= mix(v);
        h = h.wrapping_mul(M);
        i += 8;
    }
    if i < len {
        let mut v: u64 = 0;
        let mut k = 0;
        while i + k < len {
            v |= (buf[i + k] as u64) << (8 * k);
            k += 1;
        }
        h ^= mix(v);
        h = h.wrapping_mul(M);
    }
    mix(h)
}

/// `kiseki/describe`'s `uid_hash` of a chip with raw unique id `uid`
/// (STM32: the 12 UID bytes in memory order; RP2040: the 8-byte unique id
/// of its flash chip): [`fasthash64`] with [`UID_HASH_SEED`] (user
/// decision 2026-12-02); 0 for a chip without one (empty `uid`), meaning
/// "not known" (a chip whose real hash is exactly 0, probability 2^-64, is
/// therefore also reported as unknown and refused: safe). Its low 6 bytes are the chip's Katapult CAN UUID
/// ([`katapult_can_uuid`]). Device ids and discovery keys keep [`hash64`].
pub const fn uid_hash(uid: &[u8]) -> u64 {
    if uid.is_empty() {
        0
    } else {
        fasthash64(uid, UID_HASH_SEED)
    }
}

/// The Katapult CAN UUID of a chip whose [`uid_hash`] is `h`: its low 6
/// bytes, least significant first, in the order they travel in Katapult's
/// CAN messages (`uuid[i] = (h >> 8 i) & 0xFF`; user decision 2026-12-02).
pub const fn katapult_can_uuid(h: u64) -> [u8; 6] {
    let mut u = [0u8; 6];
    let mut i = 0;
    while i < 6 {
        u[i] = (h >> (8 * i)) as u8;
        i += 1;
    }
    u
}

/// Shared test vector tying the UID hash's byte and word order between the
/// firmware (`DeviceInfo::uid_hash` = [`uid_hash`] over the UID bytes in
/// memory order from the UID base, as `embassy_stm32::uid::uid()` gives
/// them) and the flash step (`probe-rs read b32 <base> 3`: three 32-bit
/// words, each little-endian in memory). Used by this crate's tests and by
/// `kiseki-flash`'s (the probe-read path and a simulated board's report).
pub mod uid_vector {
    /// The UID as three 32-bit words read over SWD at the UID base (word 0
    /// at the base).
    pub const WORDS: [u32; 3] = [0x0031_0045, 0x3532_5104, 0x2036_3746];
    /// The same UID as the firmware's bytes (memory order).
    pub const BYTES: [u8; 12] = [69, 0, 49, 0, 4, 81, 50, 53, 70, 55, 54, 32];
    /// [`super::uid_hash`] of [`BYTES`]: the `uid_hash` both sides must get.
    pub const HASH: u64 = super::uid_hash(&BYTES);
}

/// What a chip suffix adds to a device id: `-` and four characters.
pub const CHIP_SUFFIX_LEN: usize = 5;
/// Longest prefix of a chip-suffixed device id: the full id fits
/// [`DEVICE_ID_MAX`].
pub const CHIP_SUFFIX_PREFIX_MAX: usize = DEVICE_ID_MAX - CHIP_SUFFIX_LEN;
/// The four characters a chip without a usable unique id puts where the
/// hex digits go ([`chip_suffix`] is `None`): not hex, so such a board
/// never answers to a chip-suffixed id a printer config can name, and it is
/// listed under `<prefix>-none` (no `-0000` that could pass for a real
/// chip).
pub const NO_CHIP_SUFFIX: [u8; 4] = *b"none";

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Longest unique id whose all-zero and all-0xFF forms
/// [`UNINFORMATIVE_UID_HASHES`] covers (STM32: 12 bytes, RP2040: 8).
const UNINFORMATIVE_UID_MAX: usize = 16;

/// [`uid_hash`] of every unique id of 1..=[`UNINFORMATIVE_UID_MAX`] bytes
/// that are all 0x00 or all 0xFF: values a real chip id never has (an
/// erased or unreadable id, or the zeros the RP2040 firmware keeps when
/// its flash unique id cannot be read).
const UNINFORMATIVE_UID_HASHES: [u64; 2 * UNINFORMATIVE_UID_MAX] = {
    let mut out = [0u64; 2 * UNINFORMATIVE_UID_MAX];
    let zeros = [0u8; UNINFORMATIVE_UID_MAX];
    let ones = [0xffu8; UNINFORMATIVE_UID_MAX];
    let mut n = 1;
    while n <= UNINFORMATIVE_UID_MAX {
        out[2 * (n - 1)] = uid_hash(zeros.split_at(n).0);
        out[2 * (n - 1) + 1] = uid_hash(ones.split_at(n).0);
        n += 1;
    }
    out
};

/// Whether a chip whose [`uid_hash`] is `h` has a unique id that tells it
/// from other chips: not when `h` is 0 (no unique id at all, the
/// simulator by default) nor when its id was all 0x00 or all 0xFF bytes
/// (erased or unreadable; on the RP2040 a failed flash unique-id read
/// leaves zeros). Such chips get no chip suffix ([`chip_suffix`]), so two
/// of them never pose as distinct boards.
pub const fn uid_hash_is_informative(h: u64) -> bool {
    if h == 0 {
        return false;
    }
    let mut i = 0;
    while i < UNINFORMATIVE_UID_HASHES.len() {
        if UNINFORMATIVE_UID_HASHES[i] == h {
            return false;
        }
        i += 1;
    }
    true
}

/// The chip suffix of a chip whose [`uid_hash`] is `h` (user decision
/// 2026-12-05): the first four hex digits of its Katapult CAN UUID as
/// Katapult prints it, wire order ([`katapult_can_uuid`] bytes 0 and 1,
/// lowercase), so UUID `1c5d71fffcd7` gives `1c5d`. `None` when the chip
/// has no usable unique id ([`uid_hash_is_informative`]: none at all, or
/// all 0x00 / all 0xFF bytes); the board then reports `<prefix>-none`.
pub const fn chip_suffix(h: u64) -> Option<[u8; 4]> {
    if !uid_hash_is_informative(h) {
        return None;
    }
    let u = katapult_can_uuid(h);
    Some(chip_suffix_of_katapult_uuid(&u))
}

/// The chip suffix of the board whose Katapult CAN UUID is `u` (wire
/// order): its first four hex digits, lowercase.
pub const fn chip_suffix_of_katapult_uuid(u: &[u8; 6]) -> [u8; 4] {
    [
        HEX[(u[0] >> 4) as usize],
        HEX[(u[0] & 15) as usize],
        HEX[(u[1] >> 4) as usize],
        HEX[(u[1] & 15) as usize],
    ]
}

/// The device id of an image built with a chip suffix: `prefix`, `-`, and
/// [`chip_suffix`] of `uid_hash` ([`NO_CHIP_SUFFIX`] when it has none). The
/// firmware (USB serial and identify alike) and the simulator form it
/// here. `prefix` is checked by the build ([`CHIP_SUFFIX_PREFIX_MAX`]); a
/// longer one is cut, never a panic.
pub fn chip_suffixed_id(prefix: &str, uid_hash: u64) -> DeviceId {
    let mut buf = [0u8; DEVICE_ID_MAX];
    let p = prefix.as_bytes();
    let n = p.len().min(CHIP_SUFFIX_PREFIX_MAX);
    let suffix = match chip_suffix(uid_hash) {
        Some(s) => s,
        None => NO_CHIP_SUFFIX,
    };
    for (d, s) in buf.iter_mut().zip(p.iter().take(n)) {
        *d = *s;
    }
    if let Some(d) = buf.get_mut(n) {
        *d = b'-';
    }
    for (d, s) in buf.iter_mut().skip(n + 1).zip(suffix) {
        *d = s;
    }
    DeviceId::from_bytes(buf.get(..n + CHIP_SUFFIX_LEN).unwrap_or(&[])).unwrap_or_default()
}

/// A chip-suffixed device id split into its prefix and its four hex
/// digits, or `None` if `id` is not one: a valid device id of the form
/// `<prefix>-xxxx`, `xxxx` lowercase hex, the prefix itself a valid id of
/// at most [`CHIP_SUFFIX_PREFIX_MAX`] characters.
pub fn split_chip_suffixed_id(id: &str) -> Option<(&str, &str)> {
    check_device_id(id.as_bytes()).ok()?;
    let (prefix, suffix) = id.rsplit_once('-')?;
    let hex = suffix.len() == 4
        && suffix
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    (hex && prefix.len() <= CHIP_SUFFIX_PREFIX_MAX && check_device_id(prefix.as_bytes()).is_ok())
        .then_some((prefix, suffix))
}

/// The default device id of a chip with unique id `uid`: the top 60 bits of
/// [`hash64`] as [`DERIVED_ID_LEN`] base-32 characters.
pub fn derive_device_id(uid: &[u8]) -> DeviceId {
    let h = hash64(uid);
    let mut out = [0u8; DERIVED_ID_LEN];
    for (i, c) in out.iter_mut().enumerate() {
        let shift = 59u32.saturating_sub(5 * i as u32 + 4);
        let v = ((h >> 4) >> shift) & 31;
        *c = ID_ALPHABET.get(v as usize).copied().unwrap_or(b'0');
    }
    DeviceId::from_bytes(&out).unwrap_or_default()
}

/// Width of a CAN discovery key, bits.
pub const DISCOVERY_KEY_BITS: u32 = 48;

/// The CAN discovery key of a device: 48 bits of [`hash64`] over the chip's
/// unique id (or, without one, a per-instance salt) followed by the device
/// id. The UID makes two devices with the *same* id (a duplicated override)
/// still have different keys, so discovery finds both and the host can
/// report the duplicate.
pub fn discovery_key(uid: &[u8], id: &DeviceId) -> u64 {
    let mut buf = [0u8; 64 + DEVICE_ID_MAX + 1];
    let u = uid.len().min(64);
    let mut n = 0;
    for (d, s) in buf.iter_mut().zip(uid.iter().take(u)) {
        *d = *s;
        n += 1;
    }
    if let Some(b) = buf.get_mut(n) {
        *b = 0xff; // separator: uid and id cannot run into each other
    }
    n += 1;
    let idb = id.as_str().as_bytes();
    if let Some(d) = buf.get_mut(n..n + idb.len()) {
        d.copy_from_slice(idb);
        n += idb.len();
    }
    hash64(buf.get(..n).unwrap_or(&[])) >> (64 - DISCOVERY_KEY_BITS)
}

/// Response to [`crate::Identify`]: the stable part of the protocol (see
/// the module docs). Field order and encoding are frozen.
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// [`crate::PROTOCOL_VERSION`] the firmware was built with.
    pub protocol_version: u16,
    /// [`crate::SCHEMA_HASH`] the firmware was built with.
    pub schema_hash: u64,
    /// Device build hash; what "needs reflash" depends on. One `u64` in two
    /// halves (`kiseki_board::build_word`, K-622): the upper 32 bits a
    /// decoded must-match word (6 reserved bits 0, an 8-bit board-name
    /// hash, the CPU code, the variant (flash size or boot2), the
    /// bootloader-offset code, the link kind), the lower 32 bits a hash of
    /// everything else that shapes the image (board file, link name,
    /// firmware options, cargo features, bench terms). 0 for a simulated
    /// device without a board.
    pub build_hash: u64,
    /// Device id.
    pub device_id: DeviceId,
    /// Firmware version (the firmware crate's version).
    pub firmware: FirmwareVersion,
    /// The first appended field (K-475): which image the device runs
    /// ([`ImageId`]). Optional on the wire: a device whose firmware is
    /// older than the field sends none, and [`decode_identity`] gives
    /// [`ImageId::NONE`] for it.
    pub image_id: ImageId,
}

/// Which firmware image a device runs (K-475): 32 bits of a hash of the
/// image's loadable bytes (every `PT_LOAD` segment of its ELF, addresses
/// and bytes, as written to flash) with the 4 bytes of the id itself taken
/// as zero, so the id does not depend on itself. `ks-fw build` computes it
/// after the link and writes it into the image's `IMAGE_ID` static, which
/// the firmware reports here; the flash step's come-back check compares
/// the device's with the ELF's. Two images of the same source, toolchain
/// and options built in the same directory are byte-identical
/// (`fw/rustc-remap.sh`), so they have the same id; any change of code,
/// data or build identity gives another one (up to a 2^-32 chance).
///
/// On the wire 4 bytes, little-endian, fixed width (not a varint): the
/// whole room the identify reply has after its frozen core
/// ([`IDENTITY_EXTENSION_BUDGET`]); the reply still fits
/// [`crate::MIN_LINK_MESSAGE`] after a 4-byte sequence number, because the
/// real protocol version and build hash are short varints
/// ([`IDENTITY_REPLY_MAX`]). Two values mean not known:
/// 0 ([`ImageId::NONE`]: firmware older than the field, or a simulated
/// device) and `0xffffffff` ([`ImageId::UNSTAMPED`]: an image whose id was
/// never written, as cargo links it without `ks-fw build`).
#[derive(Serialize, Deserialize, Schema, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ImageId(pub [u8; 4]);

impl ImageId {
    /// Not known (see the type's docs).
    pub const NONE: ImageId = ImageId([0; 4]);
    /// The firmware's initial value of its image-id static, before
    /// `ks-fw build` writes the id there: not known either.
    pub const UNSTAMPED: ImageId = ImageId([0xff; 4]);
    /// Encoded size, bytes.
    pub const WIRE_LEN: usize = 4;

    /// From the 32-bit value.
    pub const fn from_u32(v: u32) -> Self {
        ImageId(v.to_le_bytes())
    }

    /// The 32-bit value as sent.
    pub const fn get(self) -> u32 {
        u32::from_le_bytes(self.0)
    }

    /// The value, `None` when not known ([`ImageId::NONE`],
    /// [`ImageId::UNSTAMPED`]).
    pub const fn known(self) -> Option<u32> {
        match self.get() {
            0 | u32::MAX => None,
            v => Some(v),
        }
    }
}

impl core::fmt::Debug for ImageId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ImageId({:08x})", self.get())
    }
}

/// Eight lowercase hex digits; `none` when not known.
impl core::fmt::Display for ImageId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.known() {
            Some(v) => write!(f, "{v:08x}"),
            None => f.write_str("none"),
        }
    }
}

/// The image id of an image whose loadable bytes are `segments` (load
/// address, bytes; in any order, none overlapping) with the id's own 4
/// bytes at load address `id_at` (any value there; they are hashed as
/// zero): [`hash64`] over each segment in address order as its address
/// and length (`u32` little-endian each) and its bytes, the low 32 bits,
/// with 0 and `0xffffffff` ([`ImageId::NONE`], [`ImageId::UNSTAMPED`])
/// taken as 1 and `0xfffffffe`. Host side only in practice
/// (the build stamps the id, the flash step reads it); `const`-free and
/// allocation-free so it stays in this crate beside the type.
pub fn compute_image_id(segments: &mut [(u32, &[u8])], id_at: u32) -> ImageId {
    segments.sort_unstable_by_key(|(a, _)| *a);
    // hash64 one byte at a time, the same steps as `hash64` over the
    // concatenation, without building it.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |b: u8| {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for (addr, bytes) in segments.iter() {
        for b in addr.to_le_bytes() {
            feed(b);
        }
        for b in u32::try_from(bytes.len()).unwrap_or(u32::MAX).to_le_bytes() {
            feed(b);
        }
        for (i, b) in bytes.iter().enumerate() {
            let at = u64::from(*addr) + i as u64;
            let masked = at >= u64::from(id_at) && at < u64::from(id_at) + ImageId::WIRE_LEN as u64;
            feed(if masked { 0 } else { *b });
        }
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    let v = match (h ^ (h >> 31)) as u32 {
        0 => 1,
        u32::MAX => u32::MAX - 1,
        v => v,
    };
    ImageId::from_u32(v)
}

/// Decode an identify response body: the frozen core field by field, then
/// the appended [`Identity::image_id`] if the device sent one
/// ([`ImageId::NONE`] if not), ignoring whatever a newer device appended
/// after that.
pub fn decode_identity(body: &[u8]) -> Result<Identity, crate::CodecError> {
    decode_identity_ext(body).map(|(v, _rest)| v)
}

/// [`decode_identity`], also returning the bytes after the fields this
/// host knows: where later extension fields live. Read each with
/// [`take_optional`], in order; an older device simply has fewer (or
/// none).
pub fn decode_identity_ext(body: &[u8]) -> Result<(Identity, &[u8]), crate::CodecError> {
    fn take<'a, T: serde::Deserialize<'a>>(
        b: &'a [u8],
    ) -> Result<(T, &'a [u8]), crate::CodecError> {
        postcard::take_from_bytes(b).map_err(|_| crate::CodecError::BadBody)
    }
    let (protocol_version, b) = take(body)?;
    let (schema_hash, b) = take(b)?;
    let (build_hash, b) = take(b)?;
    let (device_id, b) = take(b)?;
    let (firmware, b) = take(b)?;
    let (image_id, b) = take_optional::<ImageId>(b)?;
    Ok((
        Identity {
            protocol_version,
            schema_hash,
            build_hash,
            device_id,
            firmware,
            image_id: image_id.unwrap_or(ImageId::NONE),
        },
        b,
    ))
}

/// Read one optional extension field: `None` if the reply ended (an older
/// device), an error if bytes are there but do not decode.
pub fn take_optional<'a, T: serde::Deserialize<'a>>(
    rest: &'a [u8],
) -> Result<(Option<T>, &'a [u8]), crate::CodecError> {
    if rest.is_empty() {
        return Ok((None, rest));
    }
    postcard::take_from_bytes(rest)
        .map(|(v, r)| (Some(v), r))
        .map_err(|_| crate::CodecError::BadBody)
}

/// Response to [`crate::ChipIdEp`] (`kiseki/chip-id`, key `0x1d`): the
/// frozen chip-id message (user decision 2026-12-16, K-924). A host reads
/// it from a device on any schema, so it can address the Katapult node
/// the board resets into without [`crate::Describe`]. Field order and
/// encoding are frozen; later versions may only append fields, which
/// [`decode_chip_id`] skips. Largest reply: a 6-byte header and a 10-byte
/// varint, far below [`crate::MIN_LINK_MESSAGE`].
#[derive(Serialize, Deserialize, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChipId {
    /// [`uid_hash`] of the chip's unique id (postcard varint), the same
    /// value as `kiseki/describe`'s `uid_hash`: 0 when the chip has none.
    /// Its low 6 bytes are the chip's Katapult CAN UUID
    /// ([`katapult_can_uuid`]).
    pub uid_hash: u64,
}

/// Largest encoded [`ChipId`] reply: a 6-byte header and a 10-byte varint.
pub const CHIP_ID_REPLY_MAX: usize = 6 + 10;
const _: () = assert!(CHIP_ID_REPLY_MAX <= crate::MIN_LINK_MESSAGE);

/// Decode a chip-id response body: the frozen field, ignoring whatever a
/// newer device appended (returned as the rest, for
/// [`take_optional`]).
pub fn decode_chip_id(body: &[u8]) -> Result<(ChipId, &[u8]), crate::CodecError> {
    let (uid_hash, rest) =
        postcard::take_from_bytes::<u64>(body).map_err(|_| crate::CodecError::BadBody)?;
    Ok((ChipId { uid_hash }, rest))
}

/// Bytes left in [`crate::MIN_LINK_MESSAGE`] for identity extensions
/// after the 3-byte header and the largest frozen core (57 bytes): 4,
/// all taken by [`Identity::image_id`] ([`ImageId::WIRE_LEN`]). The core
/// never grows; extensions must stay within this, anything more belongs
/// in `kiseki/describe`.
pub const IDENTITY_EXTENSION_BUDGET: usize = crate::MIN_LINK_MESSAGE - 3 - IDENTITY_CORE_MAX;
const _: () = assert!(ImageId::WIRE_LEN <= IDENTITY_EXTENSION_BUDGET);

/// Largest identify reply a Kiseki device sends: the longest header
/// (a 4-byte sequence number: 6 bytes), [`crate::PROTOCOL_VERSION`] as
/// the varint it is (1 byte while it is below 128), a schema hash of 10
/// varint bytes, a build hash of at most 9 (its 6 reserved top bits are 0:
/// `kiseki_board::build_word`), the longest id and firmware strings, and
/// the image id. It fits [`crate::MIN_LINK_MESSAGE`], so the image id is
/// sent whatever sequence width the host used; a protocol version above
/// 127 or a build hash with a reserved bit set would break this (a
/// compile-time assertion).
pub const IDENTITY_REPLY_MAX: usize = 6
    + varint_len(crate::PROTOCOL_VERSION as u64)
    + 10
    + 9
    + 1
    + DEVICE_ID_MAX
    + 1
    + FIRMWARE_MAX
    + ImageId::WIRE_LEN;
const _: () = assert!(IDENTITY_REPLY_MAX <= crate::MIN_LINK_MESSAGE);

/// Bytes of `v` as a postcard varint.
const fn varint_len(v: u64) -> usize {
    let bits = 64 - v.leading_zeros() as usize;
    if bits == 0 { 1 } else { bits.div_ceil(7) }
}
/// Largest encoded frozen core: u16 (3) + 2 x u64 (10 + 10) + id (1 + 20)
/// + firmware (1 + 12).
pub const IDENTITY_CORE_MAX: usize = 3 + 10 + 10 + 1 + DEVICE_ID_MAX + 1 + FIRMWARE_MAX;

#[cfg(test)]
mod tests {
    #[test]
    fn uid_vector_words_bytes_and_hash_agree() {
        use super::uid_vector::{BYTES, HASH, WORDS};
        let mut b = [0u8; 12];
        for (c, w) in b.chunks_mut(4).zip(WORDS) {
            c.copy_from_slice(&w.to_le_bytes());
        }
        assert_eq!(b, BYTES);
        assert_eq!(super::uid_hash(&BYTES), HASH);
        assert_eq!(super::uid_hash(&[]), 0);
    }

    /// The user's three vectors (2026-12-02): input 00 01 02 ..., seed
    /// 0xA16231A7; the 12-byte one has body and tail, the 8-byte one a body
    /// chunk and no tail.
    #[test]
    fn fasthash64_user_vectors() {
        let b: [u8; 12] = core::array::from_fn(|i| i as u8);
        let cases: [(usize, u64, [u8; 6]); 3] = [
            (
                12,
                0x3682_FC2D_02AE_A490,
                [0x90, 0xa4, 0xae, 0x02, 0x2d, 0xfc],
            ),
            (
                8,
                0x7B6C_5DF6_4CAA_EF65,
                [0x65, 0xef, 0xaa, 0x4c, 0xf6, 0x5d],
            ),
            (
                0,
                0x6B47_8D90_C664_1BBC,
                [0xbc, 0x1b, 0x64, 0xc6, 0x90, 0x8d],
            ),
        ];
        for (n, h, uuid) in cases {
            assert_eq!(
                super::fasthash64(&b[..n], super::UID_HASH_SEED),
                h,
                "{n} bytes"
            );
            assert_eq!(super::katapult_can_uuid(h), uuid, "{n} bytes");
        }
        // uid_hash keeps 0 for "no unique id" (fasthash64 of nothing is not 0).
        assert_eq!(super::uid_hash(&b[..12]), 0x3682_FC2D_02AE_A490);
        assert_eq!(super::uid_hash(&b[..8]), 0x7B6C_5DF6_4CAA_EF65);
    }

    extern crate std;
    use super::*;
    use std::collections::HashSet;
    use std::string::String;

    #[test]
    fn id_validation() {
        assert!(is_valid_device_id("toolhead"));
        assert!(is_valid_device_id("a"));
        assert!(is_valid_device_id("ebb36-1"));
        assert!(is_valid_device_id(&"a".repeat(DEVICE_ID_MAX)));
        assert_eq!(check_device_id(b""), Err(DeviceIdError::Empty));
        assert_eq!(
            check_device_id("a".repeat(DEVICE_ID_MAX + 1).as_bytes()),
            Err(DeviceIdError::TooLong)
        );
        assert_eq!(check_device_id(b"Tool"), Err(DeviceIdError::BadChar));
        assert_eq!(check_device_id(b"a_b"), Err(DeviceIdError::BadChar));
        assert_eq!(check_device_id(b"a b"), Err(DeviceIdError::BadChar));
        assert_eq!(check_device_id(b"-a"), Err(DeviceIdError::Dash));
        assert_eq!(check_device_id(b"a-"), Err(DeviceIdError::Dash));
        assert!(parse_device_id("x1").is_ok());
    }

    /// The chip suffix is the first four hex digits of the Katapult UUID
    /// as printed (wire order), not the low 16 bits as a number: toolhead
    /// 0's `1c5d71fffcd7` is `1c5d`, toolhead 1's `7572a3173ee8` `7572`.
    #[test]
    fn chip_suffix_is_the_katapult_uuid_prefix() {
        let h0 = 0x0000_d7fc_ff71_5d1c_u64;
        assert_eq!(katapult_can_uuid(h0), [0x1c, 0x5d, 0x71, 0xff, 0xfc, 0xd7]);
        assert_eq!(chip_suffix(h0), Some(*b"1c5d"));
        assert_eq!(
            chip_suffix_of_katapult_uuid(&[0x75, 0x72, 0xa3, 0x17, 0x3e, 0xe8]),
            *b"7572"
        );
        // The user's fasthash64 vector: UUID 90a4ae022dfc.
        assert_eq!(chip_suffix(0x3682_FC2D_02AE_A490), Some(*b"90a4"));
        assert_eq!(chip_suffix(0), None);
        assert_eq!(
            chip_suffixed_id("trident-ebb36", h0).as_str(),
            "trident-ebb36-1c5d"
        );
        assert_eq!(
            chip_suffixed_id("trident-ebb36", 0).as_str(),
            "trident-ebb36-none"
        );
        // The longest prefix fills DEVICE_ID_MAX exactly; a longer one is cut.
        let p = "a".repeat(CHIP_SUFFIX_PREFIX_MAX);
        let id = chip_suffixed_id(&p, h0);
        assert_eq!(id.as_str().len(), DEVICE_ID_MAX);
        assert!(is_valid_device_id(id.as_str()));
        assert_eq!(chip_suffixed_id(&"a".repeat(30), h0), id);
        // Every hash gives a valid id with a hex suffix that splits back.
        for i in 1..2000u64 {
            let h = hash64(&i.to_le_bytes());
            let id = chip_suffixed_id("tool", h);
            let (p, s) = split_chip_suffixed_id(id.as_str()).unwrap();
            assert_eq!((p, s.as_bytes()), ("tool", &chip_suffix(h).unwrap()[..]));
        }
    }

    /// A unique id that tells nothing (none, all 0x00, all 0xFF, as an
    /// erased or unreadable id, or the zeros an RP2040 keeps when its
    /// flash unique id cannot be read) gives `-none` on every chip family,
    /// never a hex suffix shared by every such board.
    #[test]
    fn uninformative_uid_gives_no_chip_suffix() {
        for n in [8usize, 12, 1, 16] {
            for fill in [0x00u8, 0xff] {
                let uid = std::vec![fill; n];
                let h = uid_hash(&uid);
                assert_ne!(h, 0);
                assert!(!uid_hash_is_informative(h), "{n} x {fill:#x}");
                assert_eq!(chip_suffix(h), None, "{n} x {fill:#x}");
                assert_eq!(chip_suffixed_id("tool", h).as_str(), "tool-none");
            }
        }
        assert_eq!(
            chip_suffixed_id("tool", uid_hash(&[])).as_str(),
            "tool-none"
        );
        // A real id, even mostly zeros or 0xFF, keeps its hex suffix.
        let mut uid = [0u8; 12];
        uid[11] = 1;
        assert!(chip_suffix(uid_hash(&uid)).is_some());
        let mut uid = [0xffu8; 8];
        uid[0] = 0xfe;
        assert!(chip_suffix(uid_hash(&uid)).is_some());
        assert!(chip_suffix(uid_vector::HASH).is_some());
    }

    #[test]
    fn split_chip_suffixed_ids() {
        assert_eq!(
            split_chip_suffixed_id("trident-ebb36-1c5d"),
            Some(("trident-ebb36", "1c5d"))
        );
        assert_eq!(split_chip_suffixed_id("t-0000"), Some(("t", "0000")));
        for bad in [
            "trident-ebb36",
            "trident-ebb36-1C5D",
            "trident-ebb36-1c5",
            "trident-ebb36-1c5d0",
            "trident-ebb36-none",
            "-1c5d",
            "1c5d",
            "a--1c5d",
            "abcdefghijklmnop-1c5d",
        ] {
            assert_eq!(split_chip_suffixed_id(bad), None, "{bad}");
        }
        assert!(split_chip_suffixed_id("abcdefghijklmno-1c5d").is_some());
    }

    #[test]
    fn derived_ids_are_valid_stable_and_distinct() {
        let a = derive_device_id(&[1, 2, 3]);
        assert_eq!(a, derive_device_id(&[1, 2, 3]));
        assert_eq!(a.as_str().len(), DERIVED_ID_LEN);
        assert!(is_valid_device_id(a.as_str()));
        // Golden value: the id of a UID must never change between builds.
        assert_eq!(derive_device_id(&[0u8; 12]).as_str(), "q0eysk1s87ex");
        // Structured UIDs (as STM32: lot / wafer / x,y counting up) give
        // distinct ids.
        let mut seen = HashSet::new();
        for x in 0..64u8 {
            for y in 0..64u8 {
                let uid = [x, 0, y, 0, 7, 1, b'L', b'O', b'T', b'1', b'2', b'3'];
                assert!(seen.insert(String::from(derive_device_id(&uid).as_str())));
            }
        }
    }

    /// Golden vectors: the id derivation and the discovery key are frozen
    /// once firmware ships (a change renames every user's devices and
    /// invalidates their configs). The UID is taken as the 12 bytes in
    /// memory order from the UID base address (STM32: UID[31:0] at the
    /// lowest address, little endian; `embassy_stm32::uid::uid()`), so a
    /// UID register dump of `03020100 07060504 0b0a0908` is the slice
    /// `00 01 .. 0b`.
    #[test]
    fn golden_vectors() {
        let uid: [u8; 12] = core::array::from_fn(|i| i as u8);
        assert_eq!(derive_device_id(&uid).as_str(), "fcv1wa6xwhgt");
        assert_eq!(derive_device_id(&[0u8; 12]).as_str(), "q0eysk1s87ex");
        let id = DeviceId::new("q0eysk1s87ex").unwrap();
        assert_eq!(discovery_key(&[0u8; 12], &id), 0x76c8_d8cb_67e5);
        assert_eq!(
            discovery_key(&uid, &derive_device_id(&uid)),
            0xdcc2_228d_85c9
        );
    }

    #[test]
    fn discovery_key_separates_duplicate_ids() {
        let id = DeviceId::new("same").unwrap();
        let a = discovery_key(&[1], &id);
        let b = discovery_key(&[2], &id);
        assert_ne!(a, b);
        assert!(a < 1 << DISCOVERY_KEY_BITS);
        assert_eq!(a, discovery_key(&[1], &id));
    }

    #[test]
    fn short_str_roundtrip_and_limits() {
        let id = DeviceId::new("abc").unwrap();
        let mut buf = [0u8; 32];
        let b = postcard::to_slice(&id, &mut buf).unwrap();
        assert_eq!(b, &[3, b'a', b'b', b'c']);
        let back: DeviceId = postcard::from_bytes(b).unwrap();
        assert_eq!(back, id);
        assert!(DeviceId::new(&"a".repeat(21)).is_none());
        let long = postcard::to_slice("a".repeat(21).as_str(), &mut buf).unwrap();
        assert!(postcard::from_bytes::<DeviceId>(long).is_err());
    }

    #[test]
    fn identity_prefix_tolerates_appended_fields() {
        let id = Identity {
            protocol_version: 12,
            schema_hash: 0x1234,
            build_hash: 7,
            device_id: DeviceId::new("dev").unwrap(),
            firmware: FirmwareVersion::new("0.1.0").unwrap(),
            image_id: ImageId::from_u32(0x1a2b_3c4d),
        };
        let mut buf = [0u8; 64];
        let n = postcard::to_slice(&id, &mut buf).unwrap().len();
        // A future device appends a field after the image id.
        buf[n] = 0x55;
        assert_eq!(decode_identity(&buf[..n + 1]).unwrap(), id);
        // Old host, new device and new host, old device: a "version 3"
        // reply with one more extension field (`uptime_s: u32`).
        let mut v2 = [0u8; 64];
        let m = postcard::to_slice(&(id, 4000u32), &mut v2).unwrap().len();
        assert_eq!(decode_identity(&v2[..m]).unwrap(), id); // old host
        let (core, rest) = decode_identity_ext(&v2[..m]).unwrap(); // new host
        let (up, rest) = take_optional::<u32>(rest).unwrap();
        assert_eq!((core, up, rest.len()), (id, Some(4000), 0));
        let (core, rest) = decode_identity_ext(&buf[..n]).unwrap(); // new host, old device
        assert_eq!((core, take_optional::<u32>(rest).unwrap().0), (id, None));
        // A device older than the image id: the five frozen fields only.
        let old = n - ImageId::WIRE_LEN;
        let (core, rest) = decode_identity_ext(&buf[..old]).unwrap();
        assert_eq!(
            (core.image_id, rest.len()),
            (ImageId::NONE, 0),
            "an old device's reply has no image id"
        );
        assert_eq!(core.build_hash, 7);
        // A truncated core is an error, not a short identity; so is a cut
        // image id.
        assert!(decode_identity(&buf[..old - 1]).is_err());
        assert!(decode_identity(&buf[..n - 1]).is_err());
        assert_eq!(IDENTITY_CORE_MAX, 57);
        assert_eq!(IDENTITY_EXTENSION_BUDGET, 4);
        // Frozen encoding: version, hash, board hash as varints, then the
        // two strings, then the image id as 4 fixed little-endian bytes.
        assert_eq!(
            &buf[..n],
            &[
                12, 0xb4, 0x24, 7, 3, b'd', b'e', b'v', 5, b'0', b'.', b'1', b'.', b'0', 0x4d,
                0x3c, 0x2b, 0x1a
            ]
        );
    }

    /// The chip-id reply (K-924): one varint, appendable; a cut varint is
    /// an error.
    #[test]
    fn chip_id_prefix_tolerates_appended_fields() {
        let c = ChipId {
            uid_hash: 0x0000_d7fc_ff71_5d1c,
        };
        let mut buf = [0u8; 32];
        let n = postcard::to_slice(&c, &mut buf).unwrap().len();
        assert_eq!(&buf[..n], &[0x9c, 0xba, 0xc5, 0xfb, 0xcf, 0xff, 0x35]);
        assert_eq!(decode_chip_id(&buf[..n]).unwrap(), (c, &[][..]));
        // A future device appends a field.
        let m = postcard::to_slice(&(c, 7u32), &mut buf).unwrap().len();
        let (got, rest) = decode_chip_id(&buf[..m]).unwrap();
        assert_eq!((got, take_optional::<u32>(rest).unwrap().0), (c, Some(7)));
        assert!(decode_chip_id(&buf[..n - 1]).is_err());
        assert!(decode_chip_id(&[]).is_err());
        assert_eq!(
            decode_chip_id(&[0]).unwrap().0,
            ChipId { uid_hash: 0 },
            "no unique id"
        );
    }

    #[test]
    fn image_id_display_and_none() {
        assert_eq!(ImageId::from_u32(0xab).to_string(), "000000ab");
        assert_eq!(ImageId::NONE.to_string(), "none");
        assert_eq!(ImageId::NONE.known(), None);
        assert_eq!(ImageId::UNSTAMPED.known(), None);
        assert_eq!(ImageId::UNSTAMPED.to_string(), "none");
        assert_eq!(ImageId::from_u32(7).known(), Some(7));
        assert_eq!(ImageId::default(), ImageId::NONE);
    }

    /// The id hashes addresses and bytes, takes its own 4 bytes as zero
    /// (so writing it does not change it), does not depend on segment
    /// order, and is never 0. Golden value: a change of the function is
    /// a change of every image's id.
    #[test]
    fn image_id_masks_itself_and_sees_every_byte() {
        let code: std::vec::Vec<u8> = (0..64u8).collect();
        let data = [9u8; 8];
        let id = |code: &[u8], data: &[u8], at: u32| {
            compute_image_id(&mut [(0x2000_0000 + 0x100, data), (0x0800_0000, code)], at)
        };
        let base = id(&code, &data, 0x0800_0010);
        assert_eq!(base, ImageId::from_u32(0x0881_407a), "golden: {base:?}");
        // The 4 bytes at the id's address do not count; the ones beside do.
        let mut stamped = code.clone();
        stamped[0x10..0x14].copy_from_slice(&base.0);
        assert_eq!(id(&stamped, &data, 0x0800_0010), base);
        let mut beside = code.clone();
        beside[0x14] ^= 1;
        assert_ne!(id(&beside, &data, 0x0800_0010), base);
        beside = code.clone();
        beside[0x0f] ^= 1;
        assert_ne!(id(&beside, &data, 0x0800_0010), base);
        // Another byte of data, another address, another id position.
        assert_ne!(id(&code, &[9, 9, 9, 9, 9, 9, 9, 8], 0x0800_0010), base);
        assert_ne!(
            compute_image_id(&mut [(0x0800_0004, &code[..])], 0x0800_0014),
            compute_image_id(&mut [(0x0800_0000, &code[..])], 0x0800_0010)
        );
        // Segment order does not matter.
        assert_eq!(
            compute_image_id(
                &mut [(0x0800_0000, &code[..]), (0x2000_0100, &data[..])],
                0x0800_0010
            ),
            base
        );
        assert_ne!(base, ImageId::NONE);
    }
}
