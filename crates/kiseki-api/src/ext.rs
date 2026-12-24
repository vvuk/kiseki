// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sessions (`session.*`, `motion.position`: any client) and the extension
//! host protocol (`ext.*`: only between the daemon and a plugin's host).
//!
//! A host speaks the envelope of the daemon API, one JSON message per
//! frame, with these additions:
//!
//! ```text
//! host -> daemon   {"id":1,"method":"ext.hello","params":{"plugin":"tune","version":"1.0"}}
//!                  {"method":"ext.yield","params":{"seen":4,"until":12.5}}      (no answer)
//!                  {"method":"ext.log","params":{"level":"info","message":"x"}} (no answer)
//!                  {"id":2,"method":"session.call","params":{"session":3,"gcode":"G1 X10"}}
//! daemon -> host   {"id":1,"method":"ext.invoke","params":{"command":"TUNE","params":{"N":3},"session":3}}
//!                  {"method":"ext.cancel","params":{"session":3,"reason":"..."}}
//!                  {"method":"ext.tick","params":{"now":12.5}}
//! host -> daemon   {"id":1,"result":{"output":["done"]}}     (the command returned)
//! ```
//!
//! **Bytes** go in a message of their own, right behind the request they
//! belong to (`stage.configure`), which says how many they are.
//!
//! The ids of the two directions are separate. **The yield rule**: after
//! reading what the daemon sent, a host works until nothing is ready and
//! then sends `ext.yield`; it works again only when it is sent something.
//! In a virtual world the daemon holds time still until the yield.
//!
//! **A host process** that the daemon starts (`extension exec=`) has the
//! connection as its standard input: one end of a Unix stream socket, read
//! and written. Each message is a frame: [`frame_header`], then the
//! message. The end of the stream is the daemon's request to exit.

use crate::{Ack, ApiError, Call, ErrorCode, HomeParams, Level, Response, parse_request};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// `session.open` -> the session's number, once it has the command thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOpenResult {
    /// Names the session in `session.call` and `session.close`.
    pub session: u64,
}

/// `session.close` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCloseParams {
    /// The session.
    pub session: u64,
}

/// `session.call` parameters: the session and exactly one operation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionCallParams {
    /// The session.
    pub session: u64,
    /// One G-code line (a macro call included).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gcode: Option<String>,
    /// A linear move.
    #[serde(default, rename = "move", skip_serializing_if = "Option::is_none")]
    pub move_to: Option<SessionMove>,
    /// Pressure advance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pa: Option<SessionPa>,
    /// Wait until everything queued has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<Ack>,
    /// Home axes (none given: all).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<HomeParams>,
}

/// `session.call {move}`: absolute, in machine coordinates (no G-code
/// offset, no `G92`, no speed or flow factor); axes not given stay.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionMove {
    /// mm.
    #[serde(default)]
    pub x: Option<f64>,
    /// mm.
    #[serde(default)]
    pub y: Option<f64>,
    /// mm.
    #[serde(default)]
    pub z: Option<f64>,
    /// Filament, mm (absolute, as `motion.position`'s `queued.e`).
    #[serde(default)]
    pub e: Option<f64>,
    /// mm/s.
    pub feed: f64,
}

/// `session.call {pa}`: absent values are kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionPa {
    /// s.
    #[serde(default)]
    pub advance: Option<f64>,
    /// s.
    #[serde(default)]
    pub smooth_time: Option<f64>,
}

/// The operation of a `session.call`.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionOp {
    /// One G-code line.
    Gcode(String),
    /// A move.
    Move(SessionMove),
    /// Pressure advance.
    Pa(SessionPa),
    /// Drain the queue.
    Idle,
    /// Home.
    Home(HomeParams),
}

impl SessionCallParams {
    /// The one operation, or why there is not exactly one.
    pub fn op(self) -> Result<SessionOp, ApiError> {
        let mut ops = [
            self.gcode.map(SessionOp::Gcode),
            self.move_to.map(SessionOp::Move),
            self.pa.map(SessionOp::Pa),
            self.idle.map(|_| SessionOp::Idle),
            self.home.map(SessionOp::Home),
        ]
        .into_iter()
        .flatten();
        match (ops.next(), ops.next()) {
            (Some(op), None) => Ok(op),
            _ => Err(ApiError::new(
                ErrorCode::BadRequest,
                "session.call: give exactly one of gcode, move, pa, idle, home",
            )),
        }
    }
}

/// `session.call` -> the operation was accepted (`idle`, `home` and a line
/// that waits: has finished).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCallResult {
    /// The line's output (M114, notes); empty for the other operations.
    pub output: Vec<String>,
    /// The machine state afterwards, as text.
    pub machine: String,
    /// The handle of the moves that the operation queued, for
    /// `motion.moves`; absent when it queued none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moves: Option<u64>,
}

/// `motion.moves` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MotionMovesParams {
    /// Handles from `session.call`, at most [`MOVES_MAX`].
    pub moves: Vec<u64>,
}

/// Handles that one `motion.moves` may ask for.
pub const MOVES_MAX: usize = 1024;

/// `motion.moves` ->.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MotionMovesResult {
    /// One per handle asked for, in that order; `null`: not known yet,
    /// because the motion queue may still change the move's speeds.
    pub moves: Vec<Option<MoveTimes>>,
}

/// When the moves of one handle run. Times are print times: seconds on the
/// daemon's clock, as `ext.tick`'s `now` and a stream's first column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoveTimes {
    /// The motors begin; `null`: a stop came before it.
    pub start: Option<f64>,
    /// They are through with it, the tail of the input shaper included.
    pub end: Option<f64>,
    /// The longest part in which every motor runs at a constant speed;
    /// `null`: there is none.
    pub cruise: Option<CruiseTimes>,
    /// A stop or a fault ended it before its target.
    pub cut_short: bool,
}

/// [`MoveTimes::cruise`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CruiseTimes {
    /// From here.
    pub start: f64,
    /// To here.
    pub end: f64,
    /// The speed along the path, mm/s.
    pub speed: f64,
    /// Where the motors have the toolhead at `start`: X, Y, Z, E in mm,
    /// machine frame. Behind the plan by the input shaper's delay.
    pub position: [f64; 4],
    /// The motors at `start`, by stepper name.
    pub motors: BTreeMap<String, CruiseMotor>,
}

/// A motor in [`CruiseTimes::motors`]. At the time `t` of the constant part
/// it is commanded to `usteps + speed * (t - start)`, without the offset of a
/// motion stage.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CruiseMotor {
    /// Microsteps at `start`, in the count of `steppers.<name>.usteps`,
    /// which is their whole part (rounded down).
    pub usteps: f64,
    /// Microsteps per second, negative when they count down.
    pub speed: f64,
    /// `steppers.<name>.reference_epoch` of that count.
    pub reference_epoch: u64,
}

/// `motion.history` parameters.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MotionHistoryParams {
    /// Print times, in any order, at most [`HISTORY_MAX`].
    pub times: Vec<f64>,
}

/// Times that one `motion.history` may ask for.
pub const HISTORY_MAX: usize = 1024;

/// `motion.history` ->.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MotionHistoryResult {
    /// The motors that every [`PastPosition`] lists, by stepper name.
    pub steppers: Vec<String>,
    /// One per time asked for, in that order.
    pub positions: Vec<Past>,
}

/// An answer of [`MotionHistoryResult`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Past {
    /// Where it was.
    At(PastPosition),
    /// It is not known.
    Missing {
        /// Why.
        missing: Missing,
    },
}

/// The machine at a past time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PastPosition {
    /// Where the motors had the toolhead: X, Y, Z in mm, machine frame (a
    /// bed mesh's correction is in it); `null`: the axis was not homed.
    pub position: [Option<f64>; 3],
    /// Per motor, microsteps in the count of `steppers.<name>.usteps`, which
    /// is their whole part (rounded down). With the pressure advance, and
    /// with the offset of a motion stage.
    pub usteps: Vec<f64>,
    /// Per motor, the `steppers.<name>.reference_epoch` of that count.
    pub reference_epochs: Vec<u64>,
}

/// Why there is no [`PastPosition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// Longer ago than is kept.
    Old,
    /// Not known yet: in the future, or in a move that still holds the
    /// machine, such as a homing or a probing.
    Pending,
    /// It never will be: around a fault.
    Gap,
}

/// `stream.open` parameters.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StreamOpenParams {
    /// What to sample, an object id: `accelerometers.<name>`.
    pub source: String,
    /// Samples per second: 800, 1600 or 3200; `null`: `sample-rate` of the
    /// config's `resonance-test`.
    #[serde(default)]
    pub rate: Option<u16>,
    /// Range, g: 2, 4, 8 or 16 (`null`: 16).
    #[serde(default)]
    pub range: Option<u8>,
    /// It ends by itself after so many seconds, at most 120 (`null`: 120).
    #[serde(default)]
    pub seconds: Option<f64>,
}

/// `stream.open` ->. The samples follow as [`StreamBatch`]es.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamOpenResult {
    /// Its number, for `stream.close` and in its batches.
    pub stream: u64,
    /// What each column of a row is; the first is the print time.
    pub columns: Vec<String>,
    /// The unit of each column.
    pub units: Vec<String>,
    /// Samples per second, nominal.
    pub rate: u16,
    /// Range, g.
    pub range: u8,
    /// Its time limit, s.
    pub seconds: f64,
    /// How well the sample times can agree with those of the motion, at
    /// best, ms. As [`StreamCloseResult::align_ms`].
    pub align_ms: f64,
}

/// `stream.close` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StreamCloseParams {
    /// The stream.
    pub stream: u64,
}

/// `stream.close` ->. What was sampled before it may still follow, up to the
/// batch without rows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StreamCloseResult {
    /// Why it ended, if it had ended by itself before.
    pub ended: Option<String>,
    /// Samples given a time, those of dropped batches included.
    pub samples: u64,
    /// Batches with samples.
    pub batches: u64,
    /// Of those, dropped because the client did not read fast enough.
    pub dropped_batches: u64,
    /// Samples in them.
    pub dropped_samples: u64,
    /// Gaps in the samples from the sensor.
    pub gaps: u64,
    /// Samples lost before they got here.
    pub lost: u64,
    /// Overflows of the sensor's buffer: more was lost, how much is not
    /// known.
    pub overflows: u64,
    /// A bound on the error of a sample's time against the motion's, ms: the
    /// time at which the chip had the sample ready. The delay of the chip's
    /// own filter comes before that and is not included.
    pub align_ms: f64,
}

/// A batch of a stream, a binary message: the stream's number and the
/// batch's, counted from 0 with the dropped ones (both `u64`), then rows of
/// `f64`, one per column; all little-endian. One without rows is the last.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StreamBatch {
    /// The stream.
    pub stream: u64,
    /// Its number: a jump means dropped batches.
    pub batch: u64,
    /// The rows, one after the other.
    pub values: Vec<f64>,
}

impl StreamBatch {
    /// As a message.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(16 + 8 * self.values.len());
        b.extend(self.stream.to_le_bytes());
        b.extend(self.batch.to_le_bytes());
        for v in &self.values {
            b.extend(v.to_le_bytes());
        }
        b
    }

    /// From a message; `None`: not one.
    pub fn parse(b: &[u8]) -> Option<Self> {
        let (words, []) = b.as_chunks::<8>() else {
            return None;
        };
        let (head, rows) = words.split_first_chunk::<2>()?;
        Some(Self {
            stream: u64::from_le_bytes(head[0]),
            batch: u64::from_le_bytes(head[1]),
            values: rows.iter().map(|w| f64::from_le_bytes(*w)).collect(),
        })
    }
}

/// `ext.data_dir` ->.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ExtDataDirResult {
    /// The plugin's own directory, absolute; it exists.
    pub dir: String,
}

/// `ext.state.set` parameters: values of the plugin's object
/// `ext.<plugin>`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ExtStateSetParams {
    /// By field, of the type that the manifest's `object` gives it; `null`:
    /// no value. The other fields stay.
    pub values: BTreeMap<String, serde_json::Value>,
}

/// Bytes that all values of a plugin's object may take, as JSON.
pub const EXT_STATE_MAX: usize = 16 * 1024;

/// `motion.position` -> both views, machine coordinates; an axis that is
/// not homed is `null`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MotionPositionResult {
    /// Where the queue ends.
    pub queued: QueuedPosition,
    /// Where the toolhead is.
    pub live: crate::objects::Axes3Opt,
}

/// The queued view of `motion.position`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedPosition {
    /// mm.
    pub x: Option<f64>,
    /// mm.
    pub y: Option<f64>,
    /// mm.
    pub z: Option<f64>,
    /// Filament, mm.
    pub e: f64,
}

// ----------------------------------------------------------------- stages

/// `stage.configure` parameters: put an instance of a stage of the calling
/// plugin on a motor, in place of the one there.
///
/// The bytes the instance is made from are not in here. With `params_len`
/// above 0 they are the host's very next message, one binary frame of that
/// length.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StageConfigureParams {
    /// The stage's name in the manifest.
    pub stage: String,
    /// The motor: a stepper's name (`stepper-x`).
    pub motor: String,
    /// Bytes of parameters that follow, at most [`MAX_MESSAGE`].
    #[serde(default)]
    pub params_len: u32,
    /// Values of live controls, by name. One not given keeps the value that
    /// this stage has on the motor, or starts at the manifest's default.
    #[serde(default)]
    pub controls: BTreeMap<String, f64>,
    /// `steppers.<motor>.reference_epoch` that the parameters were made for:
    /// refused when it is another one now. `null`: the one at this call.
    /// Either way it must stay the same until the stage is in force, unless
    /// the stage does not use the position
    /// ([`StageMotorState::uses_position`]): a given one is then compared at
    /// this call only.
    #[serde(default)]
    pub reference_epoch: Option<u64>,
    /// What the instance is, in the plugin's words, at most [`MAX_TAG`]
    /// bytes: a value it was made with or a hash of its parameters.
    /// [`StageMotorState::tag`] gives it back as long as the instance is
    /// there, also to a later start of the plugin.
    #[serde(default)]
    pub tag: String,
}

/// The longest [`StageConfigureParams::tag`], bytes.
pub const MAX_TAG: usize = 64;

/// `stage.clear` parameters: take a stage off a motor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageClearParams {
    /// The stage's name in the manifest.
    pub stage: String,
    /// The motor.
    pub motor: String,
    /// The plugin whose stage it is: needed from a client that is no plugin.
    /// A plugin can name only itself, and need not.
    #[serde(default)]
    pub plugin: Option<String>,
}

/// `stage.set` parameters: live controls of an installed stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StageSetParams {
    /// The stage's name in the manifest.
    pub stage: String,
    /// The motor; `null`: every motor the stage is on.
    #[serde(default)]
    pub motor: Option<String>,
    /// Values by name; the others stay.
    pub controls: BTreeMap<String, f64>,
}

/// A motion stage of a plugin (`ext.<plugin>.stages`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageState {
    /// Its name in the manifest.
    pub name: String,
    /// Its kind (`motor-offset`).
    pub kind: String,
    /// Why its library is not loaded; `null`: it is, and can be configured.
    pub error: Option<String>,
    /// The motors it is on.
    pub motors: Vec<StageMotorState>,
    /// The motors it was on and is not any more, since the daemon started. A
    /// motor that is neither here nor in `motors` has not had the stage.
    pub gone: Vec<StageGone>,
}

/// A motor that a stage was on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageGone {
    /// The motor.
    pub motor: String,
    /// Who took the stage off.
    pub by: StageGoneBy,
}

/// Who took a stage off a motor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum StageGoneBy {
    /// The plugin itself.
    Plugin,
    /// A client, in the name of the printer's owner, also when the stage was
    /// not on the motor at that moment. This stays over a new start of the
    /// machine, until the plugin configures the stage again.
    Client,
    /// Nobody: the machine that it was on ended.
    Machine,
}

/// A stage on a motor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageMotorState {
    /// The motor, as `stage.configure` names it.
    pub motor: String,
    /// What the plugin called the instance when it configured it; empty:
    /// nothing.
    pub tag: String,
    /// The stage uses the motor's position, so it is muted when the position
    /// reference changes; `false`: it goes on, and only a violation mutes it.
    pub uses_position: bool,
    /// Why the stage is not applied until it is configured again: `enable`,
    /// `disable`, `home`, `fault`, `driver setup` (the motor's position
    /// reference is another one) or `violation`; `null`: it is applied.
    pub muted: Option<String>,
    /// The live controls as set last; a move that is queued already may
    /// still have the ones before.
    pub controls: BTreeMap<String, f64>,
    /// The share of the motion since the stage was configured in which it
    /// was held back because the motor's queue had no room for it, 0 to 1;
    /// `null`: nothing has moved with it yet.
    pub held_back: Option<f64>,
    /// Times this stage broke its promise on this motor since the machine
    /// came up or, if later, since another stage was on the motor.
    pub violations: u64,
    /// What the last one did.
    pub last_violation: Option<String>,
}

// ------------------------------------------------------------------ hosts

/// `ext.restart` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtRestartParams {
    /// The plugin.
    pub plugin: String,
}

/// Where a plugin's extension host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HostStatus {
    /// Its process runs and has not said `ext.hello` yet.
    Starting,
    /// It serves the plugin's commands.
    Ready,
    /// It ended by itself; it is started again after a pause.
    Restarting,
    /// It ended too often, or cannot be started: `ext.restart` or a
    /// `config.reload` tries again.
    Failed,
}

/// A plugin's extension host as the daemon keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HostState {
    /// The plugin.
    #[schemars(extend("x-unit" = "none"))]
    pub plugin: String,
    /// Where it is.
    #[schemars(extend("x-unit" = "none"))]
    pub state: HostStatus,
    /// Its process, while one runs.
    #[schemars(extend("x-unit" = "none"))]
    pub pid: Option<u32>,
    /// Times it was started again since the daemon or its config started.
    #[schemars(extend("x-unit" = "count"))]
    pub restarts: u32,
    /// Why it last ended by itself or could not be started.
    #[schemars(extend("x-unit" = "none"))]
    pub last_error: Option<String>,
}

// ------------------------------------------------------------ host protocol

/// The largest message a host may send, bytes.
pub const MAX_MESSAGE: usize = 1 << 20;

/// Bytes of a frame's header.
pub const FRAME_HEADER: usize = 5;

/// What a frame carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// JSON (UTF-8, no newline needed).
    Text,
    /// Bytes: the parameters of a [`StageConfigureParams`].
    Binary,
}

/// The header of a frame of `len` bytes: the kind (0 text, 1 binary), then
/// the length as a little-endian `u32`. `None`: longer than that holds.
pub fn frame_header(kind: FrameKind, len: usize) -> Option<[u8; FRAME_HEADER]> {
    let [a, b, c, d] = u32::try_from(len).ok()?.to_le_bytes();
    let kind = match kind {
        FrameKind::Text => 0,
        FrameKind::Binary => 1,
    };
    Some([kind, a, b, c, d])
}

/// The kind and length a header names; `None`: no such kind.
pub fn parse_frame_header(h: [u8; FRAME_HEADER]) -> Option<(FrameKind, usize)> {
    let [kind, a, b, c, d] = h;
    let kind = match kind {
        0 => FrameKind::Text,
        1 => FrameKind::Binary,
        _ => return None,
    };
    Some((
        kind,
        usize::try_from(u32::from_le_bytes([a, b, c, d])).ok()?,
    ))
}

/// `ext.hello`: the host's first message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtHelloParams {
    /// The plugin it serves (the manifest's name).
    pub plugin: String,
    /// The host's own version, for the log.
    #[serde(default)]
    pub version: String,
}

/// `ext.hello` -> what the host needs to start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtHelloResult {
    /// Daemon time now, seconds.
    pub now: f64,
    /// Virtual time: the daemon holds time still while the host works, so
    /// the host must do its work before it yields (no worker processes).
    pub lockstep: bool,
    /// The plugin's options: the config's values or the defaults.
    pub options: BTreeMap<String, Value>,
}

/// `ext.yield`: nothing is ready; the host waits to be sent something.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtYieldParams {
    /// Messages the host has read so far, all of them counted. A yield
    /// that has not seen everything sent does not count: the host is about
    /// to read more.
    pub seen: u64,
    /// Daemon time of the host's next timer (`null`: none): an `ext.tick`
    /// comes then.
    #[serde(default)]
    pub until: Option<f64>,
}

/// `ext.log`: an event under the plugin's name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtLogParams {
    /// Its level.
    pub level: Level,
    /// Its text.
    pub message: String,
}

/// `ext.invoke`: run a command of the manifest. Its response ends the
/// command and its session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtInvokeParams {
    /// The command.
    pub command: String,
    /// Every parameter of the manifest: number, bool or string.
    pub params: BTreeMap<String, Value>,
    /// The session opened for it.
    pub session: u64,
}

/// The result of an `ext.invoke`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtInvokeResult {
    /// The command's output lines.
    #[serde(default)]
    pub output: Vec<String>,
}

/// `ext.cancel`: the session has ended; its command should clean up. Calls
/// in it are refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtCancelParams {
    /// The session.
    pub session: u64,
    /// Why.
    pub reason: String,
}

/// `ext.tick`: the time of the last yield's `until` has come.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtTickParams {
    /// Daemon time now, never before that `until`.
    pub now: f64,
}

/// A message to a host other than the API's own.
#[derive(Debug, Clone, PartialEq)]
pub enum ToHost {
    /// A request; the host answers with this id.
    Invoke(u64, ExtInvokeParams),
    /// No answer.
    Cancel(ExtCancelParams),
    /// No answer.
    Tick(ExtTickParams),
}

impl ToHost {
    /// One line of JSON (no newline).
    pub fn to_line(&self) -> String {
        match self {
            Self::Invoke(id, p) => {
                serde_json::json!({"id": id, "method": "ext.invoke", "params": p})
            }
            Self::Cancel(p) => serde_json::json!({"method": "ext.cancel", "params": p}),
            Self::Tick(p) => serde_json::json!({"method": "ext.tick", "params": p}),
        }
        .to_string()
    }

    /// The other direction (a host reads it); `None`: not one of these.
    pub fn parse(text: &str) -> Option<Self> {
        let mut v: Value = serde_json::from_str(text).ok()?;
        let p = v.get_mut("params").map(Value::take)?;
        match v.get("method")?.as_str()? {
            "ext.invoke" => Some(Self::Invoke(
                v.get("id")?.as_u64()?,
                serde_json::from_value(p).ok()?,
            )),
            "ext.cancel" => serde_json::from_value(p).ok().map(Self::Cancel),
            "ext.tick" => serde_json::from_value(p).ok().map(Self::Tick),
            _ => None,
        }
    }
}

/// A message from a host.
#[derive(Debug, Clone, PartialEq)]
pub enum FromHost {
    /// `ext.hello` with its request id.
    Hello(u64, ExtHelloParams),
    /// `ext.yield`.
    Yield(ExtYieldParams),
    /// `ext.log`.
    Log(ExtLogParams),
    /// The answer to an `ext.invoke`.
    Answer(Response),
    /// A request of the daemon API.
    Call(u64, Call),
    /// Not understood: the answer to give, with the id if it had one.
    Bad(Option<u64>, ApiError),
}

impl FromHost {
    /// Parse one message.
    pub fn parse(text: &str) -> Self {
        let bad = |id, m: String| Self::Bad(id, ApiError::new(ErrorCode::BadRequest, m));
        let mut v: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => return bad(None, format!("not JSON: {e}")),
        };
        let id = v.get("id").and_then(Value::as_u64);
        let Some(method) = v.get("method").and_then(Value::as_str).map(str::to_string) else {
            // Without parameters it is an answer, and one that is not
            // understood fails the request it names, instead of leaving it
            // open for ever.
            let answer = id.is_some() && v.get("params").is_none();
            let r = match v.get("result").is_some() || v.get("error").is_some() {
                true => serde_json::from_value(v).map_err(|e| e.to_string()),
                false => Err("it has no result and no error".into()),
            };
            return match r {
                Ok(r) => Self::Answer(r),
                Err(e) if answer => Self::Answer(Response {
                    id,
                    result: None,
                    error: Some(ApiError::new(
                        ErrorCode::BadRequest,
                        format!("its host's answer is not understood: {e}"),
                    )),
                    seq: None,
                }),
                Err(e) => bad(id, format!("neither a request nor an answer: {e}")),
            };
        };
        // The host's own messages; what else begins so is the API's.
        if !matches!(method.as_str(), "ext.hello" | "ext.yield" | "ext.log") {
            return match parse_request(text) {
                Ok((id, c)) => Self::Call(id, c),
                Err((id, e)) => Self::Bad(id, e),
            };
        }
        let p = v.get_mut("params").map(Value::take).unwrap_or_default();
        let r = match (method.as_str(), id) {
            ("ext.hello", Some(id)) => serde_json::from_value(p).map(|p| Self::Hello(id, p)),
            ("ext.hello", None) => return bad(None, "ext.hello: no id".into()),
            ("ext.yield", _) => serde_json::from_value(p).map(Self::Yield),
            (_, _) => serde_json::from_value(p).map(Self::Log),
        };
        r.unwrap_or_else(|e| bad(id, format!("{method}: params: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_header_names_its_kind_and_length() {
        for (kind, len) in [(FrameKind::Text, 0), (FrameKind::Binary, 70_000)] {
            let h = frame_header(kind, len).unwrap();
            assert_eq!(parse_frame_header(h), Some((kind, len)));
        }
        assert_eq!(frame_header(FrameKind::Text, 258), Some([0, 2, 1, 0, 0]));
        assert_eq!(frame_header(FrameKind::Text, 1 << 32), None);
        assert_eq!(parse_frame_header(*b"{\"id\""), None);
    }

    #[test]
    fn a_call_has_exactly_one_operation() {
        let p = |t: &str| serde_json::from_str::<SessionCallParams>(t).unwrap().op();
        assert_eq!(
            p(r#"{"session":1,"gcode":"G28"}"#).unwrap(),
            SessionOp::Gcode("G28".into())
        );
        assert_eq!(p(r#"{"session":1,"idle":{}}"#).unwrap(), SessionOp::Idle);
        assert_eq!(
            p(r#"{"session":1,"move":{"x":1,"feed":50}}"#).unwrap(),
            SessionOp::Move(SessionMove {
                x: Some(1.0),
                feed: 50.0,
                ..Default::default()
            })
        );
        for t in [
            r#"{"session":1}"#,
            r#"{"session":1,"warp":{}}"#,
            r#"{"session":1,"idle":{},"gcode":"G28"}"#,
        ] {
            assert_eq!(p(t).unwrap_err().code, ErrorCode::BadRequest, "{t}");
        }
    }

    #[test]
    fn host_messages_round_trip_and_bad_ones_are_named() {
        for m in [
            ToHost::Invoke(
                4,
                ExtInvokeParams {
                    command: "TUNE".into(),
                    params: [("N".to_string(), Value::from(3))].into(),
                    session: 9,
                },
            ),
            ToHost::Cancel(ExtCancelParams {
                session: 9,
                reason: "x".into(),
            }),
            ToHost::Tick(ExtTickParams { now: 1.5 }),
        ] {
            assert_eq!(ToHost::parse(&m.to_line()), Some(m));
        }
        let f = FromHost::parse;
        assert!(matches!(
            f(r#"{"id":1,"method":"ext.hello","params":{"plugin":"a"}}"#),
            FromHost::Hello(1, _)
        ));
        assert_eq!(
            f(r#"{"method":"ext.yield","params":{"seen":2}}"#),
            FromHost::Yield(ExtYieldParams {
                seen: 2,
                until: None
            })
        );
        assert!(matches!(
            f(r#"{"id":1,"method":"estop"}"#),
            FromHost::Call(1, Call::Estop)
        ));
        assert!(matches!(
            f(r#"{"id":1,"result":{}}"#),
            FromHost::Answer(Response { id: Some(1), .. })
        ));
        // An answer that is not understood fails the request it names.
        for t in [
            r#"{"id":7,"result":{},"error":"text"}"#,
            r#"{"id":7,"output":[]}"#,
        ] {
            assert!(
                matches!(f(t), FromHost::Answer(Response { id: Some(7), error: Some(e), .. })
                    if e.message.contains("not understood")),
                "{t}"
            );
        }
        for (t, code) in [
            ("{", ErrorCode::BadRequest),
            (r#"{"id":7,"params":{}}"#, ErrorCode::BadRequest),
            (r#"{"method":"ext.yield"}"#, ErrorCode::BadRequest),
            (r#"{"id":1,"method":"ext.warp"}"#, ErrorCode::UnknownMethod),
        ] {
            assert!(matches!(f(t), FromHost::Bad(_, e) if e.code == code), "{t}");
        }
    }
}
