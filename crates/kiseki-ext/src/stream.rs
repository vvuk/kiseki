// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sample streams.

use crate::{Error, Printer};
use kiseki_api::Call;
use kiseki_api::ext::{
    MoveTimes, StreamBatch, StreamCloseParams, StreamCloseResult, StreamOpenParams,
    StreamOpenResult,
};
use std::collections::VecDeque;
use std::sync::{Arc, Weak};

/// One sample: the print time, then X, Y and Z of the sensor in g.
pub type Row = [f64; 4];

/// A stream that is open ([`Printer::with_stream`],
/// [`Printer::open_stream`]). It ends with [`Printer::close_stream`], with
/// its session, or when it is dropped: then the session's next operation
/// closes it first.
#[derive(Debug)]
#[must_use = "a stream that is dropped is closed"]
pub struct Stream {
    /// What the daemon said when it opened it.
    pub info: StreamOpenResult,
    /// Gone when this is.
    _held: Arc<()>,
}

/// What has come of the open stream and was not taken yet: at most what it
/// gives in its 120 s.
pub(crate) struct Incoming {
    stream: u64,
    held: Weak<()>,
    rows: VecDeque<Row>,
    /// The time of the last row that came.
    last: f64,
    ended: bool,
}

impl Incoming {
    pub(crate) fn take(&mut self, bytes: &[u8]) {
        let Some(b) = StreamBatch::parse(bytes).filter(|b| b.stream == self.stream) else {
            return;
        };
        self.ended |= b.values.is_empty();
        self.rows.extend(b.values.as_chunks::<4>().0);
        self.last = self.rows.back().map_or(self.last, |r| r[0]);
    }
}

impl Printer {
    /// Run `f` with a stream open ([`Self::open_stream`]) and close it, also
    /// when `f` fails. The answer of `f`, and what was lost meanwhile.
    pub fn with_stream<R>(
        &mut self,
        p: StreamOpenParams,
        f: impl FnOnce(&mut Self, &Stream) -> Result<R, Error>,
    ) -> Result<(R, StreamCloseResult), Error> {
        let s = self.open_stream(p)?;
        let r = f(self, &s);
        let closed = self.close_stream(s);
        Ok((r?, closed?.1))
    }

    /// Close a stream whose [`Stream`] is gone.
    pub(crate) fn close_dropped(&mut self) {
        if let Some(i) = self.stream.take_if(|i| i.held.strong_count() == 0) {
            let p = StreamCloseParams { stream: i.stream };
            let _ = self.call::<StreamCloseResult>(&Call::StreamClose(p));
        }
    }

    /// Sample a sensor (`source`: `accelerometers.<name>`) while this
    /// session moves, for `seconds` at most. Needs `stream:accel`, a session
    /// that is not a print's, and nothing moving: [`Self::idle`] first.
    ///
    /// While it is open, plain moves are all that the machine does: homing,
    /// probing and measurements are refused. The first samples come after
    /// about a second. They are kept here until taken, also during other
    /// calls, but a program that computes for more than two seconds at a
    /// time loses some ([`StreamCloseResult::dropped_samples`]).
    ///
    /// [`Self::with_stream`] closes it whatever happens.
    pub fn open_stream(&mut self, p: StreamOpenParams) -> Result<Stream, Error> {
        self.in_session()?;
        let info: StreamOpenResult = self.in_order(&Call::StreamOpen(p))?;
        let held = Arc::new(());
        self.stream = Some(Incoming {
            stream: info.stream,
            held: Arc::downgrade(&held),
            rows: VecDeque::new(),
            last: f64::NEG_INFINITY,
            ended: false,
        });
        Ok(Stream { info, _held: held })
    }

    /// The samples from print time `from` to `to`, waiting for them; those
    /// before `from` are thrown away, so take the parts of a recording in
    /// their order. It returns with fewer if the stream ends first.
    pub fn samples(&mut self, s: &Stream, from: f64, to: f64) -> Result<Vec<Row>, Error> {
        loop {
            let i = self.incoming(s)?;
            if i.ended || i.last >= to {
                let first = i.rows.partition_point(|r| r[0] < from);
                let end = i.rows.partition_point(|r| r[0] <= to).max(first);
                return Ok(i.rows.drain(..end).skip(first).collect());
            }
            self.in_session()?;
            if !self.read(None) {
                return Err(Error::Closed);
            }
        }
    }

    /// The samples of the part of a move at constant speed
    /// ([`Self::move_times`]); none if it has no such part.
    pub fn cruise_samples(&mut self, s: &Stream, t: &MoveTimes) -> Result<Vec<Row>, Error> {
        match &t.cruise {
            Some(c) => self.samples(s, c.start, c.end),
            None => Ok(Vec::new()),
        }
    }

    /// End the stream: the samples not taken yet, and what was lost.
    pub fn close_stream(&mut self, s: Stream) -> Result<(Vec<Row>, StreamCloseResult), Error> {
        self.incoming(&s)?;
        let stream = s.info.stream;
        let r = self.in_order(&Call::StreamClose(StreamCloseParams { stream }))?;
        // The answer overtakes the last samples.
        while !self.incoming(&s)?.ended {
            self.in_session()?;
            if !self.read(None) {
                return Err(Error::Closed);
            }
        }
        let rows = self
            .stream
            .take()
            .map(|i| i.rows.into())
            .unwrap_or_default();
        Ok((rows, r))
    }

    fn incoming(&mut self, s: &Stream) -> Result<&mut Incoming, Error> {
        let open = self.stream.as_mut().filter(|i| i.stream == s.info.stream);
        open.ok_or_else(|| "the stream is not open".into())
    }
}
