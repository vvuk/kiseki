// SPDX-License-Identifier: MIT OR Apache-2.0

use embedded_can::Id;

/// The data of a frame in whole words, which the CPU copies fast.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(align(4))]
pub(crate) struct Data(pub(crate) [u8; 8]);

/// A classic CAN frame: a data frame of 0 to 8 bytes or a remote frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    id: Id,
    /// Zero from `dlc` on, so that equal frames compare equal.
    data: Data,
    remote: bool,
    dlc: u8,
}

impl Frame {
    /// A data frame; `None` when `data` is longer than 8 bytes.
    pub fn new_data(id: impl Into<Id>, data: &[u8]) -> Option<Self> {
        let mut d = Data::default();
        d.0.get_mut(..data.len())?.copy_from_slice(data);
        Some(Self::from_parts(id.into(), false, data.len() as u8, d))
    }

    /// A remote frame; `None` when `dlc` is above 8.
    pub fn new_remote(id: impl Into<Id>, dlc: usize) -> Option<Self> {
        (dlc <= 8).then(|| Self::from_parts(id.into(), true, dlc as u8, Data::default()))
    }

    /// `dlc` is at most 8, and `data` is zero from there on.
    pub(crate) fn from_parts(id: Id, remote: bool, dlc: u8, data: Data) -> Self {
        debug_assert!(dlc <= 8);
        Self {
            id,
            remote,
            dlc,
            data,
        }
    }

    /// The identifier.
    pub fn id(&self) -> Id {
        self.id
    }

    /// Whether this is a remote frame.
    pub fn is_remote(&self) -> bool {
        self.remote
    }

    /// The data length code, 0 to 8.
    pub fn dlc(&self) -> usize {
        usize::from(self.dlc)
    }

    /// The data; empty for a remote frame.
    pub fn data(&self) -> &[u8] {
        let n = if self.remote { 0 } else { self.dlc() };
        self.data.0.get(..n).unwrap_or(&[])
    }
}

impl embedded_can::Frame for Frame {
    fn new(id: impl Into<Id>, data: &[u8]) -> Option<Self> {
        Self::new_data(id, data)
    }

    fn new_remote(id: impl Into<Id>, dlc: usize) -> Option<Self> {
        Self::new_remote(id, dlc)
    }

    fn is_extended(&self) -> bool {
        matches!(self.id, Id::Extended(_))
    }

    fn is_remote_frame(&self) -> bool {
        self.remote
    }

    fn id(&self) -> Id {
        self.id
    }

    fn dlc(&self) -> usize {
        self.dlc()
    }

    fn data(&self) -> &[u8] {
        self.data()
    }
}

#[cfg(feature = "defmt")]
impl defmt::Format for Frame {
    fn format(&self, f: defmt::Formatter<'_>) {
        match self.id {
            Id::Standard(id) => defmt::write!(f, "{=u16:03x}", id.as_raw()),
            Id::Extended(id) => defmt::write!(f, "{=u32:08x}", id.as_raw()),
        }
        if self.remote {
            defmt::write!(f, " remote, {=u8} bytes", self.dlc);
        } else {
            defmt::write!(f, " {=[u8]:02x}", self.data());
        }
    }
}
