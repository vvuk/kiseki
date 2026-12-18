// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Linux framebuffer back end: the size, depth and line length come
//! from `/sys/class/graphics/fbN/`, and the changed rows are written to
//! `/dev/fbN` with positioned writes. No `ioctl`, no memory map.
//!
//! The visible size is the current mode's (`mode`, or `modes` when it
//! has one line); a device whose virtual size is taller (room for a
//! second buffer) is drawn at the visible size, from its first line, so
//! `pan` must read `0,0`: a panned display is refused. When sysfs gives
//! no visible size, the virtual size is taken and the caller is told
//! ([`FbInfo::visible_assumed`]). Sizes are bounded (16 to 4096 a side,
//! a line of at most 32 KiB) so no sysfs value can overflow or ask for
//! a huge frame.
//!
//! sysfs gives no channel order: 16 bits per pixel is taken as RGB565
//! and 32 as XRGB8888, the kernel's usual layouts; other depths are
//! refused. A panel wired BGR is told by the setting
//! ([`Fbdev::with_order`]), which swaps red and blue in what is written.
#![forbid(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use crate::backend::Backend;
use crate::frame::{ChannelOrder, Frame, PixelFormat, Rect};

/// What sysfs says about a framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FbInfo {
    /// Visible width in pixels.
    pub width: u32,
    /// Visible height in pixels.
    pub height: u32,
    /// The pixel format from the depth.
    pub format: PixelFormat,
    /// Bytes from one line to the next.
    pub stride: u32,
    /// sysfs named no visible size (no `mode`, and `modes` empty or a
    /// list): the virtual size was taken, which is too tall on a double
    /// buffered device.
    pub visible_assumed: bool,
}

/// The sides a framebuffer may have (as `--size` of the preview).
const SIDE: std::ops::RangeInclusive<u32> = 16..=4096;
/// The longest line, in bytes: 4096 pixels at 4 bytes, twice over.
const MAX_STRIDE: u32 = 4096 * 4 * 2;

fn pair(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn read(dir: &Path, name: &str) -> io::Result<String> {
    let p = dir.join(name);
    std::fs::read_to_string(&p)
        .map(|s| s.trim().to_string())
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display())))
}

fn bad(dir: &Path, what: &str, v: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: {what} {v:?} not understood", dir.display()),
    )
}

/// `800x480` out of a mode line such as `U:800x480p-0`.
fn mode_size(mode: &str) -> Option<(u32, u32)> {
    let m = mode.split_once(':').map_or(mode, |(_, r)| r);
    let (w, rest) = m.split_once('x')?;
    let h: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Read a file that may be missing (`None`) or empty (`None`).
fn optional(dir: &Path, name: &str) -> Option<String> {
    read(dir, name).ok().filter(|s| !s.is_empty())
}

impl FbInfo {
    /// Read the framebuffer's sysfs directory.
    pub fn read(dir: &Path) -> io::Result<FbInfo> {
        let vs = read(dir, "virtual_size")?;
        let (vw, vh) = pair(&vs)
            .filter(|(w, h)| SIDE.contains(w) && SIDE.contains(h))
            .ok_or_else(|| bad(dir, "virtual_size (16 to 4096 a side)", &vs))?;
        // The visible size is the current mode's; the virtual size can be
        // taller (room for a second buffer). `modes` lists every mode, so
        // it names the current one only when it has one line.
        let (width, height, visible_assumed) = match optional(dir, "mode") {
            Some(m) => {
                let (w, h) = mode_size(&m).ok_or_else(|| bad(dir, "mode", &m))?;
                (w, h, false)
            }
            None => match optional(dir, "modes") {
                Some(m) if m.lines().count() == 1 => {
                    let (w, h) = mode_size(&m).ok_or_else(|| bad(dir, "modes", &m))?;
                    (w, h, false)
                }
                _ => (vw, vh, true),
            },
        };
        if !SIDE.contains(&width) || !SIDE.contains(&height) || width > vw || height > vh {
            return Err(bad(
                dir,
                "visible size",
                &format!("{width}x{height} in a virtual {vw}x{vh}"),
            ));
        }
        // Writes start at the first line: a display left panned to the
        // second buffer would not show them.
        if let Some(p) = optional(dir, "pan")
            && pair(&p) != Some((0, 0))
        {
            return Err(bad(dir, "pan (0,0 is drawn; reset the display's pan)", &p));
        }
        let bpp = read(dir, "bits_per_pixel")?;
        let format = match bpp.as_str() {
            "16" => PixelFormat::Rgb565,
            "32" => PixelFormat::Xrgb8888,
            _ => return Err(bad(dir, "bits_per_pixel (16 and 32 are drawn)", &bpp)),
        };
        let st = read(dir, "stride")?;
        let stride: u32 = st
            .parse()
            .ok()
            .filter(|&s| s <= MAX_STRIDE)
            .ok_or_else(|| bad(dir, "stride (at most 32768)", &st))?;
        let need = u64::from(width).checked_mul(format.bytes() as u64);
        if need.is_none_or(|n| u64::from(stride) < n) {
            return Err(bad(
                dir,
                "size",
                &format!("{width}x{height} stride {stride}"),
            ));
        }
        Ok(FbInfo {
            width,
            height,
            format,
            stride,
            visible_assumed,
        })
    }
}

/// The sysfs directory of a framebuffer device: `/dev/fb1` ->
/// `/sys/class/graphics/fb1`.
///
/// A symlink (a udev name such as `/dev/display`) is followed first.
pub fn sysfs_dir(device: &Path) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(device).unwrap_or_else(|_| device.to_path_buf());
    let name = real
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.starts_with("fb"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{}: not a framebuffer device (fbN)", device.display()),
            )
        })?;
    Ok(Path::new("/sys/class/graphics").join(name))
}

/// A framebuffer device.
#[derive(Debug)]
pub struct Fbdev {
    file: File,
    info: FbInfo,
    order: ChannelOrder,
    buf: Vec<u8>,
}

impl Fbdev {
    /// Open `/dev/fbN`, reading its sysfs directory.
    pub fn open(device: &Path) -> io::Result<Fbdev> {
        Fbdev::open_with(device, &sysfs_dir(device)?)
    }

    /// Open `device` described by the sysfs directory `sysfs`.
    pub fn open_with(device: &Path, sysfs: &Path) -> io::Result<Fbdev> {
        let info = FbInfo::read(sysfs)?;
        let file = OpenOptions::new()
            .write(true)
            .open(device)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", device.display())))?;
        Ok(Fbdev {
            file,
            info,
            order: ChannelOrder::Rgb,
            buf: Vec::new(),
        })
    }

    /// Write with the channels in `order` (RGB unless said).
    #[must_use]
    pub fn with_order(mut self, order: ChannelOrder) -> Fbdev {
        self.order = order;
        self
    }

    /// What sysfs said.
    pub fn info(&self) -> FbInfo {
        self.info
    }
}

impl Backend for Fbdev {
    fn size(&self) -> (u32, u32) {
        (self.info.width, self.info.height)
    }

    fn format(&self) -> PixelFormat {
        self.info.format
    }

    fn present(&mut self, frame: &Frame, rects: &[Rect]) -> io::Result<()> {
        let bpp = self.info.format.bytes() as u64;
        let stride = self.info.stride as u64;
        // Whole rows that lie back to back on the device go in one write.
        let packed = stride == frame.width() as u64 * bpp;
        for r in rects {
            if packed && r.x == 0 && r.w == frame.width() {
                self.buf.clear();
                for y in r.y..r.y + r.h {
                    frame.row_bytes(0, y, r.w, self.order, &mut self.buf);
                }
                self.file.write_all_at(&self.buf, r.y as u64 * stride)?;
                continue;
            }
            for y in r.y..r.y + r.h {
                self.buf.clear();
                frame.row_bytes(r.x, y, r.w, self.order, &mut self.buf);
                self.file
                    .write_all_at(&self.buf, y as u64 * stride + r.x as u64 * bpp)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::frame::Pixels;

    /// A temporary directory faking `/sys/class/graphics/fb0` and a plain
    /// file standing in for `/dev/fb0`.
    struct Fake {
        dir: PathBuf,
    }

    impl Fake {
        fn new(tag: &str, files: &[(&str, &str)], dev_len: usize) -> Fake {
            let dir =
                std::env::temp_dir().join(format!("kiseki-gui-fbdev-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("sys")).unwrap();
            for (n, v) in files {
                std::fs::write(dir.join("sys").join(n), format!("{v}\n")).unwrap();
            }
            std::fs::write(dir.join("fb0"), vec![0xaau8; dev_len]).unwrap();
            Fake { dir }
        }
        fn sys(&self) -> PathBuf {
            self.dir.join("sys")
        }
        fn dev(&self) -> PathBuf {
            self.dir.join("fb0")
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn reads_size_depth_and_stride() {
        let f = Fake::new(
            "info",
            &[
                ("virtual_size", "800,960"),
                ("bits_per_pixel", "16"),
                ("stride", "1600"),
                ("modes", "U:800x480p-0"),
            ],
            0,
        );
        let i = FbInfo::read(&f.sys()).unwrap();
        assert_eq!(
            i,
            FbInfo {
                width: 800,
                height: 480,
                format: PixelFormat::Rgb565,
                stride: 1600,
                visible_assumed: false
            }
        );
    }

    #[test]
    fn without_a_mode_the_virtual_size_is_used() {
        let f = Fake::new(
            "virt",
            &[
                ("virtual_size", "320,240"),
                ("bits_per_pixel", "32"),
                ("stride", "1280"),
            ],
            0,
        );
        let i = FbInfo::read(&f.sys()).unwrap();
        assert_eq!(
            (i.width, i.height, i.format),
            (320, 240, PixelFormat::Xrgb8888)
        );
    }

    #[test]
    fn refuses_what_it_cannot_draw() {
        for (tag, files, want) in [
            (
                "bpp24",
                [
                    ("virtual_size", "320,240"),
                    ("bits_per_pixel", "24"),
                    ("stride", "960"),
                ],
                "bits_per_pixel",
            ),
            (
                "stride",
                [
                    ("virtual_size", "320,240"),
                    ("bits_per_pixel", "16"),
                    ("stride", "100"),
                ],
                "stride 100",
            ),
            (
                "size",
                [
                    ("virtual_size", "320"),
                    ("bits_per_pixel", "16"),
                    ("stride", "640"),
                ],
                "virtual_size",
            ),
        ] {
            let f = Fake::new(tag, &files, 0);
            let e = FbInfo::read(&f.sys()).unwrap_err().to_string();
            assert!(e.contains(want), "{tag}: {e}");
        }
        // What overflowed u32 or asked for a 16 GiB frame (review finding).
        for (tag, vs, st, want) in [
            ("ovf", "1073741824,1", "4", "virtual_size"),
            ("huge", "65536,65536", "262144", "virtual_size"),
            ("longline", "320,240", "4294967295", "stride"),
            ("zero", "0,240", "0", "virtual_size"),
        ] {
            let f = Fake::new(
                tag,
                &[
                    ("virtual_size", vs),
                    ("bits_per_pixel", "32"),
                    ("stride", st),
                ],
                0,
            );
            let e = FbInfo::read(&f.sys()).unwrap_err().to_string();
            assert!(e.contains(want), "{tag}: {e}");
        }
        let f = Fake::new("missing", &[("virtual_size", "320,240")], 0);
        let e = FbInfo::read(&f.sys()).unwrap_err().to_string();
        assert!(e.contains("bits_per_pixel"), "{e}");
    }

    fn info_of(tag: &str, extra: &[(&str, &str)], vs: &str) -> io::Result<FbInfo> {
        let mut files = vec![
            ("virtual_size", vs),
            ("bits_per_pixel", "16"),
            ("stride", "1600"),
        ];
        files.extend_from_slice(extra);
        let f = Fake::new(tag, &files, 0);
        FbInfo::read(&f.sys())
    }

    /// The visible size of a double-buffered device, and what is not
    /// guessed (review finding: the first of a list of modes).
    #[test]
    fn the_visible_size_is_the_mode_or_a_single_listed_mode() {
        let v = "800,960";
        let i = info_of("m1", &[("mode", "U:800x480p-60")], v).unwrap();
        assert_eq!((i.width, i.height, i.visible_assumed), (800, 480, false));
        let i = info_of("m2", &[("modes", "U:800x480p-0")], v).unwrap();
        assert_eq!((i.width, i.height, i.visible_assumed), (800, 480, false));
        // A list of modes is not the current mode: the virtual size is
        // taken and said so.
        let i = info_of("m3", &[("modes", "U:1024x600p-0\nU:800x480p-0")], v).unwrap();
        assert_eq!((i.width, i.height, i.visible_assumed), (800, 960, true));
        let i = info_of("m4", &[], v).unwrap();
        assert!(i.visible_assumed);
        // A mode that is there and not understood, or does not fit, is an
        // error, not a silent fallback.
        for (tag, m) in [
            ("g1", "garbage"),
            ("g2", "U:x480p"),
            ("g3", "U:1024x600p-0"),
        ] {
            let e = info_of(tag, &[("mode", m)], v).unwrap_err().to_string();
            assert!(
                e.contains("mode") || e.contains("visible size"),
                "{tag}: {e}"
            );
        }
    }

    /// A display left panned to the second buffer is refused: writes at
    /// the first line would be invisible.
    #[test]
    fn a_panned_display_is_refused() {
        let v = "800,960";
        let i = info_of("p0", &[("mode", "U:800x480p-0"), ("pan", "0,0")], v).unwrap();
        assert_eq!(i.height, 480);
        for (tag, pan) in [("p1", "0,480"), ("p2", "10,0"), ("p3", "x")] {
            let e = info_of(tag, &[("mode", "U:800x480p-0"), ("pan", pan)], v)
                .unwrap_err()
                .to_string();
            assert!(e.contains("pan"), "{tag}: {e}");
        }
    }

    #[test]
    fn device_names_map_to_sysfs() {
        assert_eq!(
            sysfs_dir(Path::new("/dev/fb1")).unwrap(),
            Path::new("/sys/class/graphics/fb1")
        );
        assert!(sysfs_dir(Path::new("/dev/sda")).is_err());
    }

    fn painted(w: u32, h: u32) -> Frame {
        let mut fr = Frame::new(w, h, PixelFormat::Rgb565);
        if let Pixels::Rgb565(p) = frame_pixels(&mut fr) {
            for (i, px) in p.iter_mut().enumerate() {
                px.0 = i as u16 + 1;
            }
        }
        fr
    }

    fn frame_pixels(f: &mut Frame) -> &mut Pixels {
        f.pixels_mut()
    }

    /// Only the changed rectangle reaches the device, at its place,
    /// with the device's longer lines (stride) respected.
    #[test]
    fn writes_only_the_changed_rows_at_the_stride() {
        // 16 x 16 at 16 bits, lines of 40 bytes (8 bytes of padding).
        let f = Fake::new(
            "write",
            &[
                ("virtual_size", "16,16"),
                ("bits_per_pixel", "16"),
                ("stride", "40"),
            ],
            640,
        );
        let mut fb = Fbdev::open_with(&f.dev(), &f.sys()).unwrap();
        let fr = painted(16, 16);
        fb.present(
            &fr,
            &[Rect {
                x: 1,
                y: 1,
                w: 2,
                h: 2,
            }],
        )
        .unwrap();
        let dev = std::fs::read(f.dev()).unwrap();
        assert_eq!(dev.len(), 640);
        let mut want = vec![0xaau8; 640];
        for y in 1..3u32 {
            for x in 1..3u32 {
                let v = (y * 16 + x + 1) as u16;
                let at = (y * 40 + x * 2) as usize;
                want[at..at + 2].copy_from_slice(&v.to_le_bytes());
            }
        }
        assert_eq!(dev, want);
    }

    /// Full rows with no padding go in one write, and the bytes are the
    /// same as row by row.
    #[test]
    fn packed_full_rows() {
        let f = Fake::new(
            "packed",
            &[
                ("virtual_size", "16,16"),
                ("bits_per_pixel", "16"),
                ("stride", "32"),
            ],
            512,
        );
        let mut fb = Fbdev::open_with(&f.dev(), &f.sys()).unwrap();
        let fr = painted(16, 16);
        fb.present(
            &fr,
            &[Rect {
                x: 0,
                y: 0,
                w: 16,
                h: 16,
            }],
        )
        .unwrap();
        let dev = std::fs::read(f.dev()).unwrap();
        let want: Vec<u8> = (1..=256u16).flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(dev, want);
    }

    /// The channel order reaches the device, row by row and whole rows.
    #[test]
    fn bgr_reaches_the_device() {
        let f = Fake::new(
            "bgr",
            &[
                ("virtual_size", "16,16"),
                ("bits_per_pixel", "16"),
                ("stride", "32"),
            ],
            512,
        );
        let mut fb = Fbdev::open_with(&f.dev(), &f.sys())
            .unwrap()
            .with_order(ChannelOrder::Bgr);
        let mut fr = Frame::new(16, 16, PixelFormat::Rgb565);
        if let Pixels::Rgb565(p) = frame_pixels(&mut fr) {
            p.iter_mut().for_each(|px| px.0 = 0xf800);
        }
        for r in [
            Rect {
                x: 0,
                y: 0,
                w: 16,
                h: 8,
            },
            Rect {
                x: 0,
                y: 8,
                w: 15,
                h: 8,
            },
        ] {
            fb.present(&fr, &[r]).unwrap();
        }
        let dev = std::fs::read(f.dev()).unwrap();
        assert_eq!(dev[..2], 0x001f_u16.to_le_bytes());
        assert_eq!(dev[16 * 8 * 2..16 * 8 * 2 + 2], 0x001f_u16.to_le_bytes());
    }

    /// `--fb` may be a symlink to the device: the sysfs name comes from
    /// the target.
    #[test]
    fn a_symlinked_device_is_followed() {
        let f = Fake::new("link", &[], 0);
        let target = f.dir.join("fb3");
        std::fs::write(&target, b"").unwrap();
        let link = f.dir.join("display");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            sysfs_dir(&link).unwrap(),
            Path::new("/sys/class/graphics/fb3")
        );
        assert!(sysfs_dir(&f.dir.join("nolink")).is_err());
    }

    #[test]
    fn a_missing_device_is_named() {
        let f = Fake::new(
            "nodev",
            &[
                ("virtual_size", "16,16"),
                ("bits_per_pixel", "16"),
                ("stride", "32"),
            ],
            0,
        );
        let e = Fbdev::open_with(&f.dir.join("fb9"), &f.sys()).unwrap_err();
        assert!(e.to_string().contains("fb9"), "{e}");
    }
}
