// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Addressable LED chains (`neopixel`): the colours of every LED, the
//! frame bytes in the chain's colour order with the brightness cap, and
//! sending them to the device (`kiseki_proto::LedWrite`, chunks latched
//! with the last one). Owned by `crate::peripherals::Peripherals` so the
//! machine's thermal pass repeats a send that failed.

use crate::MachineError;
use kiseki_config::neopixel::NeopixelConfig;
use kiseki_host::trigger::Device;
use kiseki_link::BlockingLink;

/// One chain's state.
pub(crate) struct PixelRt {
    pub cfg: NeopixelConfig,
    /// Colour per LED, `[r, g, b, w]` 0..1, before the brightness cap.
    pub colors: Vec<[f64; 4]>,
    /// The device has the current frame.
    pub sent: bool,
}

/// One chain's state as the machine reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct NeopixelStatus {
    /// Config name.
    pub name: String,
    /// Colour per LED, `[r, g, b, w]` 0..1 (w 0 without a white channel),
    /// before the brightness cap.
    pub colors: Vec<[f64; 4]>,
}

/// Which LEDs of a chain a set touches: 0-based, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelRange {
    /// Every LED.
    All,
    /// LEDs `first..=last`.
    Span(u16, u16),
}

impl PixelRt {
    pub(crate) fn new(cfg: NeopixelConfig) -> Self {
        let colors = vec![cfg.default; usize::from(cfg.count)];
        // A chain nothing drives (`NeopixelConfig::driven`) keeps its
        // colours here and is never sent.
        Self {
            cfg,
            colors,
            sent: false,
        }
    }

    /// Frame bytes: per LED in wire order, each channel scaled by the
    /// brightness cap and rounded to a byte.
    pub(crate) fn frame(&self) -> Vec<u8> {
        let cap = self.cfg.max_brightness;
        let order = self.cfg.order.wire();
        let mut out = Vec::with_capacity(self.cfg.frame_bytes());
        for c in &self.colors {
            for &k in order {
                out.push((c[k].clamp(0.0, 1.0) * cap * 255.0).round() as u8);
            }
        }
        out
    }

    /// Check a set before anything changes.
    pub(crate) fn check(&self, range: PixelRange, rgbw: [f64; 4]) -> Result<(), MachineError> {
        let n = self.cfg.count;
        if let PixelRange::Span(a, b) = range
            && (a > b || b >= n)
        {
            return Err(MachineError::Refused(format!(
                "neopixel `{}`: LEDs {}..{} are outside 1..{n}",
                self.cfg.name,
                u32::from(a) + 1,
                u32::from(b) + 1
            )));
        }
        if rgbw.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(MachineError::Refused(format!(
                "neopixel `{}`: colour values must be 0..1",
                self.cfg.name
            )));
        }
        if rgbw[3] > 0.0 && !self.cfg.order.has_white() {
            return Err(MachineError::Refused(format!(
                "neopixel `{}`: color-order {} has no white channel",
                self.cfg.name,
                self.cfg.order.name()
            )));
        }
        Ok(())
    }

    /// Set LEDs (checked by [`PixelRt::check`]) and send the frame.
    pub(crate) fn set<L: BlockingLink>(
        &mut self,
        range: PixelRange,
        rgbw: [f64; 4],
        devs: &mut [Device<L>],
    ) -> Result<(), String>
    where
        L::Error: std::fmt::Debug,
    {
        self.check(range, rgbw).map_err(|e| e.to_string())?;
        let (a, b) = match range {
            PixelRange::All => (0, usize::from(self.cfg.count).saturating_sub(1)),
            PixelRange::Span(a, b) => (usize::from(a), usize::from(b)),
        };
        for c in self.colors.iter_mut().take(b + 1).skip(a) {
            *c = rgbw;
        }
        self.sent = false;
        self.send(devs);
        Ok(())
    }

    /// Send the frame if the device does not have it (topics: never
    /// blocks; a failed send is repeated by the next thermal pass).
    pub(crate) fn send<L: BlockingLink>(&mut self, devs: &mut [Device<L>])
    where
        L::Error: std::fmt::Debug,
    {
        if let Some(d) = devs.get_mut(self.cfg.device) {
            self.send_to(d);
        }
    }

    /// [`PixelRt::send`] to the chain's device `d`.
    pub(crate) fn send_to<L: BlockingLink>(&mut self, d: &mut Device<L>)
    where
        L::Error: std::fmt::Debug,
    {
        if self.cfg.driven
            && !self.sent
            && d.client.led_frame(self.cfg.chain, &self.frame()).is_ok()
        {
            self.sent = true;
        }
    }

    pub(crate) fn status(&self) -> NeopixelStatus {
        NeopixelStatus {
            name: self.cfg.name.clone(),
            colors: self.colors.clone(),
        }
    }
}
