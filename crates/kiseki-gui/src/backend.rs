// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where a frame goes: the display (`fbdev`), a browser on this computer
//! (`preview`) or nowhere (`memory`, the tests).
#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};

use crate::frame::{Frame, PixelFormat, Rect};

/// A display the frame is shown on.
pub trait Backend {
    /// Width and height in pixels.
    fn size(&self) -> (u32, u32);
    /// The display's pixel format (the frame is drawn in it).
    fn format(&self) -> PixelFormat;
    /// Show the rectangles of `frame` that changed.
    fn present(&mut self, frame: &Frame, rects: &[Rect]) -> std::io::Result<()>;
}

/// What a [`Memory`] back end was asked to show.
#[derive(Debug, Default, Clone)]
pub struct Presented {
    /// The changed rectangles of each frame, in order.
    pub frames: Vec<Vec<Rect>>,
}

/// The tests' back end: shows nothing and records each frame's changed
/// rectangles (the frame itself stays in [`crate::platform::Gui`]).
#[derive(Debug, Clone)]
pub struct Memory {
    size: (u32, u32),
    format: PixelFormat,
    log: Arc<Mutex<Presented>>,
}

impl Memory {
    /// A display of `width` x `height` in `format`.
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Memory {
        Memory {
            size: (width, height),
            format,
            log: Arc::default(),
        }
    }

    /// The record, shared with the back end.
    pub fn log(&self) -> Arc<Mutex<Presented>> {
        self.log.clone()
    }
}

impl Backend for Memory {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn format(&self) -> PixelFormat {
        self.format
    }

    fn present(&mut self, _frame: &Frame, rects: &[Rect]) -> std::io::Result<()> {
        if let Ok(mut l) = self.log.lock() {
            l.frames.push(rects.to_vec());
        }
        Ok(())
    }
}
