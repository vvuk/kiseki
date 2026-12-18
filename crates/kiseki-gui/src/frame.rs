// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The frame in memory, in the display's own pixel format, that Slint's
//! software renderer draws into, and the rectangles that changed.
#![forbid(unsafe_code)]

use slint::platform::software_renderer::{
    PhysicalRegion, PremultipliedRgbaColor, Rgb565Pixel, SoftwareRenderer, TargetPixel,
};

/// A pixel format of a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// 16 bits: 5 red, 6 green, 5 blue, little endian.
    Rgb565,
    /// 32 bits: 8 unused, 8 red, 8 green, 8 blue (a little-endian `u32`
    /// `0x00RRGGBB`, so bytes B, G, R, X in memory).
    Xrgb8888,
}

impl PixelFormat {
    /// Bytes per pixel.
    pub fn bytes(self) -> usize {
        match self {
            PixelFormat::Rgb565 => 2,
            PixelFormat::Xrgb8888 => 4,
        }
    }
}

/// The order of the colour channels a panel is wired for. Nothing in
/// sysfs tells a panel wired BGR from an RGB one, so it is a setting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChannelOrder {
    /// As the pixel format says.
    #[default]
    Rgb,
    /// Red and blue swapped.
    Bgr,
}

impl ChannelOrder {
    /// The words of the settings file and `--fb-order`.
    pub const WORDS: [(&'static str, ChannelOrder); 2] =
        [("rgb", ChannelOrder::Rgb), ("bgr", ChannelOrder::Bgr)];

    /// The word.
    pub fn word(self) -> &'static str {
        match self {
            ChannelOrder::Rgb => "rgb",
            ChannelOrder::Bgr => "bgr",
        }
    }
}

/// An RGB565 value with red and blue swapped.
fn swap565(v: u16) -> u16 {
    (v & 0x07e0) | (v >> 11) | (v << 11)
}

/// An XRGB8888 value with red and blue swapped.
fn swap8888(v: u32) -> u32 {
    (v & 0xff00_ff00) | ((v >> 16) & 0xff) | ((v & 0xff) << 16)
}

/// An XRGB8888 pixel (`0x00RRGGBB`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct Xrgb8888(pub u32);

impl Xrgb8888 {
    fn rgb(self) -> (u8, u8, u8) {
        ((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8)
    }
}

impl TargetPixel for Xrgb8888 {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let a = (u8::MAX - c.alpha) as u16;
        let (r, g, b) = self.rgb();
        let ch = |old: u8, new: u8| ((old as u16 * a / 255) as u8).saturating_add(new);
        *self = Self::from_rgb(ch(r, c.red), ch(g, c.green), ch(b, c.blue));
    }

    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Xrgb8888(((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }
}

/// A changed rectangle in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub w: u32,
    /// Height.
    pub h: u32,
}

impl Rect {
    /// Pixels covered.
    pub fn area(&self) -> u64 {
        self.w as u64 * self.h as u64
    }
}

/// The pixels, one buffer per format.
#[derive(Debug, Clone)]
pub enum Pixels {
    /// RGB565.
    Rgb565(Vec<Rgb565Pixel>),
    /// XRGB8888.
    Xrgb8888(Vec<Xrgb8888>),
}

/// The whole display's picture, kept between frames so that only the
/// changed region is drawn again.
#[derive(Debug, Clone)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Pixels,
}

impl Frame {
    /// A black frame.
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Frame {
        let n = width as usize * height as usize;
        let pixels = match format {
            PixelFormat::Rgb565 => Pixels::Rgb565(vec![Rgb565Pixel(0); n]),
            PixelFormat::Xrgb8888 => Pixels::Xrgb8888(vec![Xrgb8888(0); n]),
        };
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixel format.
    pub fn format(&self) -> PixelFormat {
        match self.pixels {
            Pixels::Rgb565(_) => PixelFormat::Rgb565,
            Pixels::Xrgb8888(_) => PixelFormat::Xrgb8888,
        }
    }

    /// The pixels.
    pub fn pixels(&self) -> &Pixels {
        &self.pixels
    }

    /// The pixels, to write (a test pattern, a turned copy).
    pub(crate) fn pixels_mut(&mut self) -> &mut Pixels {
        &mut self.pixels
    }

    /// Let the renderer draw what changed; returns the changed
    /// rectangles (at most three).
    pub fn render(&mut self, renderer: &SoftwareRenderer) -> Vec<Rect> {
        let stride = self.width as usize;
        let region = match &mut self.pixels {
            Pixels::Rgb565(p) => renderer.render(p, stride),
            Pixels::Xrgb8888(p) => renderer.render(p, stride),
        };
        rects(&region, self.width, self.height)
    }

    /// The colour at `(x, y)` as 8-bit RGB (RGB565 widened by repeating
    /// the high bits).
    pub fn rgb(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let i = y as usize * self.width as usize + x as usize;
        match &self.pixels {
            Pixels::Rgb565(p) => rgb565_to_rgb(p[i].0),
            Pixels::Xrgb8888(p) => p[i].rgb(),
        }
    }

    /// The whole frame as 8-bit RGB, row by row.
    pub fn to_rgb8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        for y in 0..self.height {
            for x in 0..self.width {
                let (r, g, b) = self.rgb(x, y);
                out.extend_from_slice(&[r, g, b]);
            }
        }
        out
    }

    /// The bytes of `w` pixels of row `y` from `x`, in the display's own
    /// little-endian layout with the channels in `order`, appended to
    /// `out`.
    pub fn row_bytes(&self, x: u32, y: u32, w: u32, order: ChannelOrder, out: &mut Vec<u8>) {
        let bgr = order == ChannelOrder::Bgr;
        let start = y as usize * self.width as usize + x as usize;
        let end = start + w as usize;
        match &self.pixels {
            Pixels::Rgb565(p) => {
                for px in &p[start..end] {
                    let v = if bgr { swap565(px.0) } else { px.0 };
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            Pixels::Xrgb8888(p) => {
                for px in &p[start..end] {
                    let v = if bgr { swap8888(px.0) } else { px.0 };
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
}

/// An RGB565 value as 8-bit RGB.
pub fn rgb565_to_rgb(v: u16) -> (u8, u8, u8) {
    let r = ((v >> 11) & 0x1f) as u8;
    let g = ((v >> 5) & 0x3f) as u8;
    let b = (v & 0x1f) as u8;
    (
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
    )
}

/// The renderer's region as rectangles clipped to the frame.
fn rects(region: &PhysicalRegion, width: u32, height: u32) -> Vec<Rect> {
    region
        .iter()
        .filter_map(|(pos, size)| {
            let x = pos.x.max(0) as u32;
            let y = pos.y.max(0) as u32;
            if x >= width || y >= height {
                return None;
            }
            let w = size.width.min(width - x);
            let h = size.height.min(height - y);
            (w > 0 && h > 0).then_some(Rect { x, y, w, h })
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn xrgb_blends_like_rgb8() {
        let mut p = Xrgb8888::from_rgb(200, 100, 0);
        // Half of white, premultiplied.
        p.blend(PremultipliedRgbaColor {
            red: 128,
            green: 128,
            blue: 128,
            alpha: 128,
        });
        assert_eq!(p.rgb(), (227, 177, 128));
        let mut q = Xrgb8888::from_rgb(1, 2, 3);
        q.blend(PremultipliedRgbaColor {
            red: 9,
            green: 8,
            blue: 7,
            alpha: 255,
        });
        assert_eq!(q.rgb(), (9, 8, 7));
    }

    #[test]
    fn rgb565_widens_to_full_range() {
        assert_eq!(rgb565_to_rgb(0xffff), (255, 255, 255));
        assert_eq!(rgb565_to_rgb(0), (0, 0, 0));
        assert_eq!(rgb565_to_rgb(0xf800), (255, 0, 0));
    }

    #[test]
    fn row_bytes_are_little_endian() {
        let mut f = Frame::new(2, 1, PixelFormat::Xrgb8888);
        if let Pixels::Xrgb8888(p) = &mut f.pixels {
            p[1] = Xrgb8888(0x00112233);
        }
        let mut out = Vec::new();
        f.row_bytes(1, 0, 1, ChannelOrder::Rgb, &mut out);
        assert_eq!(out, vec![0x33, 0x22, 0x11, 0x00]);
        let mut g = Frame::new(1, 1, PixelFormat::Rgb565);
        if let Pixels::Rgb565(p) = &mut g.pixels {
            p[0] = Rgb565Pixel(0xf800);
        }
        out.clear();
        g.row_bytes(0, 0, 1, ChannelOrder::Rgb, &mut out);
        assert_eq!(out, vec![0x00, 0xf8]);
    }

    /// BGR swaps red and blue and leaves green (and X) alone.
    #[test]
    fn bgr_swaps_red_and_blue() {
        let mut f = Frame::new(1, 1, PixelFormat::Xrgb8888);
        if let Pixels::Xrgb8888(p) = &mut f.pixels {
            p[0] = Xrgb8888(0x44112233);
        }
        let mut out = Vec::new();
        f.row_bytes(0, 0, 1, ChannelOrder::Bgr, &mut out);
        assert_eq!(out, vec![0x11, 0x22, 0x33, 0x44]);
        let mut g = Frame::new(1, 1, PixelFormat::Rgb565);
        for (v, want) in [
            (0xf800, 0x001f),
            (0x001f, 0xf800),
            (0x07e0, 0x07e0),
            (0x1234, 0xa222),
        ] {
            if let Pixels::Rgb565(p) = &mut g.pixels {
                p[0] = Rgb565Pixel(v);
            }
            out.clear();
            g.row_bytes(0, 0, 1, ChannelOrder::Bgr, &mut out);
            assert_eq!(out, u16::to_le_bytes(want), "{v:#06x}");
        }
    }
}
