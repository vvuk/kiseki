// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Turning the picture on the display (`display { rotate }`, `--rotate`).
//!
//! The screens are laid out and drawn at the *picture's* size (the
//! display's, with width and height swapped for 90 and 270 degrees), into
//! the frame as usual. [`Rotated`] stands between that frame and the back
//! end: it copies each changed rectangle into a frame of the display's
//! own size, turned, and hands the back end the turned rectangles. So the
//! framebuffer and the preview are rotated in software, with no `ioctl`,
//! and everything above them (the screens, the stop's place, the tests)
//! works in the picture's coordinates.
//!
//! A touch arrives in the display's pixels (the touch device's position
//! after `swap-xy` and `invert-*`, or a click on the preview's page) and
//! is turned back into the picture's by [`Rotation::to_picture`], before
//! the touch thread or the screens see it.
#![forbid(unsafe_code)]

use crate::backend::Backend;
use crate::frame::{Frame, PixelFormat, Pixels, Rect};
use crate::platform::{Input, TouchIn};

/// How far the picture is turned clockwise on the display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rotation {
    /// Not turned.
    #[default]
    R0,
    /// A quarter turn clockwise: the picture's top is at the display's
    /// right.
    R90,
    /// Upside down.
    R180,
    /// A quarter turn anticlockwise: the picture's top is at the
    /// display's left.
    R270,
}

impl Rotation {
    /// Every rotation, with its degrees.
    pub const ALL: [(u32, Rotation); 4] = [
        (0, Rotation::R0),
        (90, Rotation::R90),
        (180, Rotation::R180),
        (270, Rotation::R270),
    ];

    /// The rotation of `deg` degrees (0, 90, 180 or 270).
    pub fn of_degrees(deg: i64) -> Option<Rotation> {
        Rotation::ALL
            .iter()
            .find(|(d, _)| i64::from(*d) == deg)
            .map(|(_, r)| *r)
    }

    /// Its degrees.
    pub fn degrees(self) -> u32 {
        match self {
            Rotation::R0 => 0,
            Rotation::R90 => 90,
            Rotation::R180 => 180,
            Rotation::R270 => 270,
        }
    }

    /// Whether width and height trade places.
    pub fn quarter(self) -> bool {
        matches!(self, Rotation::R90 | Rotation::R270)
    }

    /// The picture's size on a display of `size` (or the display's size
    /// for a picture of `size`: the same swap).
    pub fn turn_size(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.quarter() { (h, w) } else { (w, h) }
    }

    /// A point of the display (`display`: its size), in pixels, as the
    /// point of the picture drawn there. Positions between pixels map
    /// continuously; the display's corners go to the picture's.
    pub fn to_picture(self, display: (u32, u32), (x, y): (f32, f32)) -> (f32, f32) {
        let last = |n: u32| n.saturating_sub(1) as f32;
        let (dw, dh) = (last(display.0), last(display.1));
        match self {
            Rotation::R0 => (x, y),
            // The inverses of `to_display`'s formulas.
            Rotation::R90 => (y, dw - x),
            Rotation::R180 => (dw - x, dh - y),
            Rotation::R270 => (dh - y, x),
        }
    }

    /// A pixel of the picture (`picture`: its size) as the display's
    /// pixel it is shown on.
    pub fn to_display(self, picture: (u32, u32), (x, y): (u32, u32)) -> (u32, u32) {
        let (pw, ph) = picture;
        match self {
            Rotation::R0 => (x, y),
            Rotation::R90 => (ph - 1 - y, x),
            Rotation::R180 => (pw - 1 - x, ph - 1 - y),
            Rotation::R270 => (y, pw - 1 - x),
        }
    }

    /// A rectangle of the picture as the display's rectangle.
    pub fn rect_to_display(self, picture: (u32, u32), r: Rect) -> Rect {
        if r.w == 0 || r.h == 0 {
            return Rect { w: 0, h: 0, ..r };
        }
        let a = self.to_display(picture, (r.x, r.y));
        let b = self.to_display(picture, (r.x + r.w - 1, r.y + r.h - 1));
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0 + 1,
            h: y1 - y0 + 1,
        }
    }
}

/// Copy the picture's rectangle `r` of `src` into `dst` (the display's
/// frame, of the turned size), turned; returns the display's rectangle.
pub fn copy_turned(rot: Rotation, src: &Frame, dst: &mut Frame, r: Rect) -> Rect {
    let pic = (src.width(), src.height());
    let out = rot.rect_to_display(pic, r);
    let dw = dst.width() as usize;
    let sw = src.width() as usize;
    match (src.pixels(), dst.pixels_mut()) {
        (Pixels::Rgb565(s), Pixels::Rgb565(d)) => copy(rot, pic, s, sw, d, dw, r),
        (Pixels::Xrgb8888(s), Pixels::Xrgb8888(d)) => copy(rot, pic, s, sw, d, dw, r),
        // The two frames are made in one format (`Rotated::new`).
        _ => {}
    }
    out
}

fn copy<P: Copy>(
    rot: Rotation,
    pic: (u32, u32),
    s: &[P],
    sw: usize,
    d: &mut [P],
    dw: usize,
    r: Rect,
) {
    for y in r.y..r.y + r.h {
        let row = y as usize * sw;
        for x in r.x..r.x + r.w {
            let (dx, dy) = rot.to_display(pic, (x, y));
            if let (Some(v), Some(t)) = (
                s.get(row + x as usize),
                d.get_mut(dy as usize * dw + dx as usize),
            ) {
                *t = *v;
            }
        }
    }
}

/// A back end behind a rotation: the screens draw the picture at
/// [`Rotation::turn_size`] of the display's size, and each frame's
/// changed rectangles are copied turned into a frame of the display's
/// size, which the back end shows. Without rotation it hands the frame
/// through untouched (no copy).
pub struct Rotated {
    inner: Box<dyn Backend>,
    rot: Rotation,
    turned: Frame,
}

impl Rotated {
    /// `inner` turned by `rot`.
    pub fn new(inner: Box<dyn Backend>, rot: Rotation) -> Rotated {
        let (w, h) = if rot == Rotation::R0 {
            (1, 1)
        } else {
            inner.size()
        };
        let turned = Frame::new(w, h, inner.format());
        Rotated { inner, rot, turned }
    }

    /// The display's own size.
    pub fn display_size(&self) -> (u32, u32) {
        self.inner.size()
    }
}

impl Backend for Rotated {
    fn size(&self) -> (u32, u32) {
        self.rot.turn_size(self.inner.size())
    }

    fn format(&self) -> PixelFormat {
        self.inner.format()
    }

    fn present(&mut self, frame: &Frame, rects: &[Rect]) -> std::io::Result<()> {
        if self.rot == Rotation::R0 {
            return self.inner.present(frame, rects);
        }
        let out: Vec<Rect> = rects
            .iter()
            .map(|r| copy_turned(self.rot, frame, &mut self.turned, *r))
            .collect();
        self.inner.present(&self.turned, &out)
    }
}

/// Touches in the display's pixels (the preview's clicks on the turned
/// picture), handed on in the picture's.
pub struct TurnedTouch {
    /// Where the turned touches go (the touch thread).
    pub inner: std::sync::Arc<dyn TouchIn>,
    /// The rotation.
    pub rot: Rotation,
    /// The display's size.
    pub display: (u32, u32),
}

impl TouchIn for TurnedTouch {
    fn input(&self, i: Input) {
        let t = |x: f32, y: f32| {
            // A lift outside the display stays outside.
            if x < 0.0 || y < 0.0 {
                (x, y)
            } else {
                self.rot.to_picture(self.display, (x, y))
            }
        };
        self.inner.input(match i {
            Input::Press { x, y } => {
                let (x, y) = t(x, y);
                Input::Press { x, y }
            }
            Input::Move { x, y } => {
                let (x, y) = t(x, y);
                Input::Move { x, y }
            }
            Input::Release { x, y } => {
                let (x, y) = t(x, y);
                Input::Release { x, y }
            }
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::backend::Memory;
    use crate::frame::Xrgb8888;
    use std::sync::{Arc, Mutex};

    /// Every pixel of the picture lands on a pixel of the display, no two
    /// on the same, and `to_picture` brings it back.
    #[test]
    fn rotations_are_bijections_and_invert() {
        for (w, h) in [(5, 3), (1, 7), (160, 160), (4, 4)] {
            for (_, r) in Rotation::ALL {
                let pic = (w, h);
                let disp = r.turn_size(pic);
                let mut seen = vec![false; (disp.0 * disp.1) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let (dx, dy) = r.to_display(pic, (x, y));
                        assert!(dx < disp.0 && dy < disp.1, "{r:?} {x},{y}");
                        let i = (dy * disp.0 + dx) as usize;
                        assert!(!seen[i], "{r:?} twice at {dx},{dy}");
                        seen[i] = true;
                        let back = r.to_picture(disp, (dx as f32, dy as f32));
                        assert_eq!(back, (x as f32, y as f32), "{r:?} {x},{y}");
                    }
                }
            }
        }
    }

    /// The quarter turn clockwise: the picture's top-left corner is at the
    /// display's top-right, its top edge down the display's right edge.
    #[test]
    fn ninety_is_clockwise() {
        // A 4 x 2 picture on a 2 x 4 display.
        let r = Rotation::R90;
        assert_eq!(r.to_display((4, 2), (0, 0)), (1, 0));
        assert_eq!(r.to_display((4, 2), (3, 0)), (1, 3));
        assert_eq!(r.to_display((4, 2), (0, 1)), (0, 0));
        assert_eq!(Rotation::R270.to_display((4, 2), (0, 0)), (0, 3));
        assert_eq!(Rotation::R180.to_display((4, 2), (0, 0)), (3, 1));
    }

    #[test]
    fn rectangles_turn_with_their_pixels() {
        let pic = (7, 5);
        let r = Rect {
            x: 1,
            y: 2,
            w: 3,
            h: 2,
        };
        for (_, rot) in Rotation::ALL {
            let out = rot.rect_to_display(pic, r);
            for y in r.y..r.y + r.h {
                for x in r.x..r.x + r.w {
                    let (dx, dy) = rot.to_display(pic, (x, y));
                    assert!(dx >= out.x && dx < out.x + out.w && dy >= out.y && dy < out.y + out.h);
                }
            }
            assert_eq!(out.area(), r.area(), "{rot:?}");
        }
    }

    /// The back end sees the turned frame: each pixel of the picture at
    /// its turned place, and the turned rectangles.
    #[test]
    fn the_back_end_gets_the_turned_frame() {
        type Kept = Arc<Mutex<Option<(Frame, Vec<Rect>)>>>;
        struct Keep(Kept, (u32, u32));
        impl Backend for Keep {
            fn size(&self) -> (u32, u32) {
                self.1
            }
            fn format(&self) -> PixelFormat {
                PixelFormat::Xrgb8888
            }
            fn present(&mut self, f: &Frame, r: &[Rect]) -> std::io::Result<()> {
                *self.0.lock().unwrap() = Some((f.clone(), r.to_vec()));
                Ok(())
            }
        }
        for (_, rot) in Rotation::ALL {
            let disp = (6, 4);
            let got = Arc::new(Mutex::new(None));
            let mut b = Rotated::new(Box::new(Keep(got.clone(), disp)), rot);
            let pic = b.size();
            assert_eq!(pic, rot.turn_size(disp));
            let mut f = Frame::new(pic.0, pic.1, PixelFormat::Xrgb8888);
            if let Pixels::Xrgb8888(p) = f.pixels_mut() {
                for (i, v) in p.iter_mut().enumerate() {
                    *v = Xrgb8888(i as u32 + 1);
                }
            }
            let all = Rect {
                x: 0,
                y: 0,
                w: pic.0,
                h: pic.1,
            };
            b.present(&f, &[all]).unwrap();
            let (shown, rects) = got.lock().unwrap().take().unwrap();
            assert_eq!((shown.width(), shown.height()), disp);
            assert_eq!(rects[0].area(), all.area());
            for y in 0..pic.1 {
                for x in 0..pic.0 {
                    let (dx, dy) = rot.to_display(pic, (x, y));
                    assert_eq!(shown.rgb(dx, dy), f.rgb(x, y), "{rot:?} {x},{y}");
                }
            }
        }
        // The preview's clicks: turned back, a lift outside left alone.
        struct Got(Mutex<Vec<Input>>);
        impl TouchIn for Got {
            fn input(&self, i: Input) {
                self.0.lock().unwrap().push(i);
            }
        }
        let got = Arc::new(Got(Mutex::new(Vec::new())));
        let t = TurnedTouch {
            inner: got.clone(),
            rot: Rotation::R90,
            display: (480, 272),
        };
        t.input(Input::Press { x: 479.0, y: 0.0 });
        t.input(Input::Release { x: -1.0, y: -1.0 });
        assert_eq!(
            *got.0.lock().unwrap(),
            vec![
                Input::Press { x: 0.0, y: 0.0 },
                Input::Release { x: -1.0, y: -1.0 }
            ]
        );
        // Not turned: the frame itself, no copy.
        let m = Memory::new(3, 2, PixelFormat::Rgb565);
        let b = Rotated::new(Box::new(m), Rotation::R0);
        assert_eq!(b.size(), (3, 2));
    }
}
