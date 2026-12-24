// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `setup.*` methods: the printer config and board files read,
//! validated and written over the API (`docs/config.md`, "Editing the
//! config over the API").
//!
//! Files are named by **file id**, never by a path from the client:
//! `printer` (the daemon's config file), `include:<relative path>` (a file
//! it includes, relative to the config's directory or to the include
//! directory it was found in), `board:<id>` (a board file the loader would
//! find), `template:<name>` (a shipped printer config, read-only).
//!
//! These methods are one [`crate::Call::Setup`] each; they are not in
//! [`crate::METHODS`] (the hello lists them after it, [`METHODS`]).

use crate::{ApiError, ErrorCode, Summary};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The largest config or board file the API reads or writes.
pub const MAX_FILE: usize = 512 * 1024;

/// The `setup.*` method names, in the hello after [`crate::METHODS`].
pub const METHODS: [&str; 18] = [
    "setup.state",
    "setup.files",
    "setup.read",
    "setup.validate",
    "setup.write",
    "setup.delete",
    "setup.backups",
    "setup.outline",
    "setup.edit",
    "setup.schema",
    "setup.board_resources",
    "setup.firmware.status",
    "setup.chips",
    "setup.chip_pins",
    "setup.flash.plan",
    "setup.flash.start",
    "setup.flash.job",
    "setup.flash.cancel",
];

/// One `setup.*` request.
#[derive(Debug, Clone, PartialEq)]
pub enum SetupCall {
    /// `setup.state` -> [`SetupState`].
    State,
    /// `setup.files` -> [`FilesResult`]: the printer config, its includes,
    /// every board the search finds, the templates.
    Files,
    /// `setup.read` -> [`ReadResult`]: a file, or one of its backups.
    Read(ReadParams),
    /// `setup.validate` -> [`ValidateResult`]: load a printer config or
    /// board file with drafts in place of files; touches no device.
    Validate(ValidateParams),
    /// `setup.write` -> [`WriteResult`]: write a file (atomic, the old
    /// content backed up), refused while printing or paused.
    Write(WriteParams),
    /// `setup.delete` -> `{}`: delete a user board or include (backed up).
    Delete(DeleteParams),
    /// `setup.backups` -> [`BackupsResult`]: a file's backups, newest first.
    Backups(BackupsParams),
    /// `setup.outline` -> [`OutlineResult`]: the nodes of KDL text with
    /// their byte ranges.
    Outline(OutlineParams),
    /// `setup.edit` -> [`EditResult`]: structured edits applied to KDL
    /// text; every byte not edited stays.
    Edit(EditParams),
    /// `setup.schema` -> [`crate::setup_schema::Schema`]: the vocabulary
    /// of printer configs or board files (the editor's guidance).
    Schema(crate::setup_schema::SetupSchemaParams),
    /// `setup.board_resources` -> [`crate::setup_schema::BoardResources`]:
    /// what a printer config can name on a board. `not-found` for an
    /// unknown board, `refused` for one whose file does not load.
    BoardResources(crate::setup_schema::BoardResourcesParams),
    /// `setup.firmware.status` ->
    /// [`crate::setup_firmware::FirmwareStatus`]: per device of the config
    /// on disk, the firmware it needs and what it runs.
    FirmwareStatus,
    /// `setup.chips` -> [`crate::setup_board::ChipsResult`]: the chips a
    /// firmware is built for (the board editor's MCU picker).
    Chips,
    /// `setup.chip_pins` -> [`crate::setup_board::ChipPins`]: what
    /// Kiseki's tables know of a chip's pins.
    ChipPins(crate::setup_board::ChipPinsParams),
    /// `setup.flash.plan` -> [`crate::setup_flash::FlashPlan`]: the
    /// tool's dry run for one device.
    FlashPlan(crate::setup_flash::FlashPlanParams),
    /// `setup.flash.start` -> [`crate::setup_flash::FlashJob`]: flash one
    /// device as a job (answered once the tool runs, or refused).
    FlashStart(crate::setup_flash::FlashStartParams),
    /// `setup.flash.job` -> [`crate::setup_flash::FlashJobResult`]: the
    /// job and its log.
    FlashJob(crate::setup_flash::FlashJobParams),
    /// `setup.flash.cancel` -> [`crate::setup_flash::FlashJob`]: cancel a
    /// job before its tool runs.
    FlashCancel(crate::setup_flash::FlashCancelParams),
}

impl SetupCall {
    /// The method name.
    pub fn method(&self) -> &'static str {
        match self {
            Self::State => "setup.state",
            Self::Files => "setup.files",
            Self::Read(_) => "setup.read",
            Self::Validate(_) => "setup.validate",
            Self::Write(_) => "setup.write",
            Self::Delete(_) => "setup.delete",
            Self::Backups(_) => "setup.backups",
            Self::Outline(_) => "setup.outline",
            Self::Edit(_) => "setup.edit",
            Self::Schema(_) => "setup.schema",
            Self::BoardResources(_) => "setup.board_resources",
            Self::FirmwareStatus => "setup.firmware.status",
            Self::Chips => "setup.chips",
            Self::ChipPins(_) => "setup.chip_pins",
            Self::FlashPlan(_) => "setup.flash.plan",
            Self::FlashStart(_) => "setup.flash.start",
            Self::FlashJob(_) => "setup.flash.job",
            Self::FlashCancel(_) => "setup.flash.cancel",
        }
    }

    /// The parameters as JSON.
    pub fn params(&self) -> Value {
        let v = match self {
            Self::State | Self::Files | Self::FirmwareStatus | Self::Chips => {
                Ok(Value::Object(serde_json::Map::new()))
            }
            Self::Read(p) => serde_json::to_value(p),
            Self::Validate(p) => serde_json::to_value(p),
            Self::Write(p) => serde_json::to_value(p),
            Self::Delete(p) => serde_json::to_value(p),
            Self::Backups(p) => serde_json::to_value(p),
            Self::Outline(p) => serde_json::to_value(p),
            Self::Edit(p) => serde_json::to_value(p),
            Self::Schema(p) => serde_json::to_value(p),
            Self::BoardResources(p) => serde_json::to_value(p),
            Self::ChipPins(p) => serde_json::to_value(p),
            Self::FlashPlan(p) => serde_json::to_value(p),
            Self::FlashStart(p) => serde_json::to_value(p),
            Self::FlashJob(p) => serde_json::to_value(p),
            Self::FlashCancel(p) => serde_json::to_value(p),
        };
        v.unwrap_or_else(|_| Value::Object(serde_json::Map::new()))
    }

    /// From a `setup.*` method name and its parameters; `None` for a name
    /// that is not one.
    pub fn parse(method: &str, params: Value) -> Option<Result<Self, ApiError>> {
        fn p<T: serde::de::DeserializeOwned>(method: &str, v: Value) -> Result<T, ApiError> {
            serde_json::from_value(v)
                .map_err(|e| ApiError::new(ErrorCode::BadRequest, format!("{method}: params: {e}")))
        }
        let c = match method {
            "setup.state" => Ok(Self::State),
            "setup.files" => Ok(Self::Files),
            "setup.read" => p(method, params).map(Self::Read),
            "setup.validate" => p(method, params).map(Self::Validate),
            "setup.write" => p(method, params).map(Self::Write),
            "setup.delete" => p(method, params).map(Self::Delete),
            "setup.backups" => p(method, params).map(Self::Backups),
            "setup.outline" => p(method, params).map(Self::Outline),
            "setup.edit" => p(method, params).map(Self::Edit),
            "setup.schema" => p(method, params).map(Self::Schema),
            "setup.board_resources" => p(method, params).map(Self::BoardResources),
            "setup.firmware.status" => Ok(Self::FirmwareStatus),
            "setup.chips" => Ok(Self::Chips),
            "setup.chip_pins" => p(method, params).map(Self::ChipPins),
            "setup.flash.plan" => p(method, params).map(Self::FlashPlan),
            "setup.flash.start" => p(method, params).map(Self::FlashStart),
            "setup.flash.job" => p(method, params).map(Self::FlashJob),
            "setup.flash.cancel" => p(method, params).map(Self::FlashCancel),
            _ => return None,
        };
        Some(c)
    }
}

/// How the printer config stands.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigKind {
    /// There is no config file: nothing is driven.
    Missing,
    /// The file has no printer in it: nothing is driven.
    Empty,
    /// The file does not load: nothing is driven.
    #[default]
    Errors,
    /// Loaded.
    Ok,
}

/// Error or warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    /// The file does not load.
    Error,
    /// It loads; worth a look.
    Warning,
}

/// One problem in a config or board file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Diagnostic {
    /// Error or warning.
    pub severity: Severity,
    /// The file id when the API knows the file (`printer`,
    /// `include:...`, `board:...`), else `null`.
    pub file: Option<String>,
    /// The file's path on the daemon's host (empty when none).
    pub path: String,
    /// 1-based line; `null` for a problem with the file as a whole.
    pub line: Option<u32>,
    /// 1-based column (characters); `null` with `line`.
    pub col: Option<u32>,
    /// What is wrong.
    pub message: String,
    /// How to fix it.
    pub help: Option<String>,
}

/// The kind of a file the API serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileKind {
    /// The daemon's printer config.
    Printer,
    /// A file the printer config includes.
    Include,
    /// A board file.
    Board,
    /// A shipped printer config to start from.
    Template,
}

/// A config or board file as the API lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigFile {
    /// The file id.
    pub id: String,
    /// Its kind.
    pub kind: FileKind,
    /// Where it is on the daemon's host.
    pub path: String,
    /// Whether `setup.write` may write it.
    pub writable: bool,
    /// Whether it exists on disk.
    pub exists: bool,
    /// Size in bytes (`null`: not there).
    pub size: Option<u64>,
    /// SHA-256 of its bytes, hex (`null`: not there).
    pub hash: Option<String>,
    /// A user board with the id of a shipped one: the id of what it hides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<String>,
    /// A board's name, a template's first comment line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// The config part of [`SetupState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupConfig {
    /// How it stands.
    pub kind: ConfigKind,
    /// Its file id (`printer`).
    pub file: String,
    /// Its path.
    pub path: String,
    /// Errors when it did not load, warnings when it did.
    pub diagnostics: Vec<Diagnostic>,
    /// The config file or a file it includes changed on disk since the
    /// daemon loaded the config that runs (`kind` and `diagnostics` are of
    /// that load, as `state.get` has it): a save not applied yet.
    #[serde(default)]
    pub changed: bool,
    /// The errors of the last load when it failed while an older config
    /// kept running (`config.reload` of a file that does not load); empty
    /// otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub load_errors: Vec<Diagnostic>,
    /// The file was named (`--config`, `$KISEKI_CONFIG`), not the default
    /// place: when it is `missing`, the path may be mistyped.
    #[serde(default)]
    pub named: bool,
}

/// `setup.state`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupState {
    /// The printer config.
    pub config: SetupConfig,
    /// The daemon's summary.
    pub summary: Summary,
    /// Whether files may be written now.
    pub writable: bool,
    /// Why not, when not.
    pub why_not: Option<String>,
    /// Where new boards are written (`<config dir>/boards`).
    pub user_board_dir: String,
    /// Whether the daemon can run `ks-fw`.
    pub fw_tool: bool,
    /// The default password ([`crate::DEFAULT_PASSWORD`]) opens the
    /// daemon's network port: anyone who reaches it can write the config.
    #[serde(default)]
    pub default_password: bool,
}

/// `setup.files`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilesResult {
    /// The files.
    pub files: Vec<ConfigFile>,
}

/// `setup.read`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadParams {
    /// The file id.
    pub id: String,
    /// A backup's name (`setup.backups`) to read instead of the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    /// The id of the file whose `include` names `id`: `id` is then
    /// `include:<name as written there>` (`..` allowed), looked for as the
    /// loader does, and the result's `info.id` is the id of the file found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// `setup.read`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadResult {
    /// The file.
    pub info: ConfigFile,
    /// Its text.
    pub text: String,
    /// SHA-256 of the text's bytes, hex.
    pub hash: String,
}

/// `setup.validate`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidateParams {
    /// The file to load: `printer`, an include (loads the printer config)
    /// or `board:<id>`.
    pub target: String,
    /// Draft texts by file id, read in place of the files.
    #[serde(default)]
    pub drafts: BTreeMap<String, String>,
}

/// A firmware option of a device as the config derives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionSummary {
    /// The option.
    pub key: String,
    /// Its value.
    pub value: String,
    /// Where it came from.
    pub from: String,
}

/// A device of a config that loads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceSummary {
    /// Its name.
    pub name: String,
    /// Its board id.
    pub board: String,
    /// Its link, as text.
    pub link: String,
    /// Its derived firmware options.
    pub options: Vec<OptionSummary>,
}

/// What a config that loads defines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidateSummary {
    /// The devices (a board file: one, named after the board).
    pub devices: Vec<DeviceSummary>,
    /// The motion axes.
    pub axes: Vec<String>,
    /// The heaters.
    pub heaters: Vec<String>,
    /// A board file's own facts (`setup.validate` of a `board:<id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<crate::setup_board::BoardSummary>,
}

/// `setup.validate`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidateResult {
    /// Whether it loads.
    pub loads: bool,
    /// Errors, or warnings when it loads.
    pub diagnostics: Vec<Diagnostic>,
    /// What it defines, when it loads.
    pub summary: Option<ValidateSummary>,
}

/// `setup.write`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WriteParams {
    /// The file id.
    pub id: String,
    /// The new text.
    pub text: String,
    /// The hash of the text this edit started from (`null`: a new file).
    pub base_hash: Option<String>,
    /// Write it even when it does not load.
    #[serde(default)]
    pub allow_errors: bool,
}

/// `setup.write`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WriteResult {
    /// The file as written.
    pub info: ConfigFile,
    /// Its new hash.
    pub hash: String,
    /// The check of the new text.
    pub diagnostics: Vec<Diagnostic>,
    /// The backup of the old content (`null`: there was none).
    pub backup: Option<String>,
}

/// The `data` of a `conflict` error of `setup.write` or `setup.delete`:
/// the file as it is on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConflictData {
    /// Its text (empty when it is not there).
    pub text: String,
    /// Its hash (`null`: not there).
    pub hash: Option<String>,
}

/// `setup.delete`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeleteParams {
    /// The file id.
    pub id: String,
    /// The hash the client last read.
    pub base_hash: String,
}

/// `setup.backups`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupsParams {
    /// The file id.
    pub id: String,
}

/// One backup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    /// Its name (pass to `setup.read`).
    pub name: String,
    /// When it was made, UTC, RFC 3339.
    pub time: String,
    /// Bytes.
    pub size: u64,
}

/// `setup.backups`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupsResult {
    /// Newest first.
    pub backups: Vec<Backup>,
}

/// `setup.outline`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineParams {
    /// The KDL text.
    pub text: String,
    /// What kind of file it is.
    pub kind: FileKind,
}

/// A byte range of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    /// First byte.
    pub start: usize,
    /// One past the last byte.
    pub end: usize,
}

/// An argument.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineArg {
    /// Its value (a number as JSON number; see `raw`).
    pub value: Value,
    /// As written.
    pub raw: String,
    /// Where.
    pub span: Span,
}

/// A property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineProp {
    /// Its key.
    pub key: String,
    /// Its value.
    pub value: Value,
    /// The value as written.
    pub raw: String,
    /// The whole `key=value`.
    pub span: Span,
}

/// One node of an outline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineNode {
    /// Its name.
    pub name: String,
    /// The node, name to last byte.
    pub span: Span,
    /// The name.
    pub name_span: Span,
    /// Its arguments.
    pub args: Vec<OutlineArg>,
    /// Its properties.
    pub props: Vec<OutlineProp>,
    /// Its children (`null`: no child block).
    pub children: Option<Vec<OutlineNode>>,
    /// The child block, braces included.
    pub children_span: Option<Span>,
}

/// `setup.outline`'s result: the nodes, or where the text does not parse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OutlineResult {
    /// It parses.
    Nodes {
        /// The top-level nodes.
        nodes: Vec<OutlineNode>,
    },
    /// It does not.
    ParseError {
        /// The first problem.
        parse_error: Diagnostic,
    },
}

/// A value to write: a JSON scalar, or `{ "raw": "<KDL value>" }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EditValue {
    /// KDL text of one value, written as it is.
    Raw {
        /// The text.
        raw: String,
    },
    /// A string, number, boolean or null.
    Plain(Value),
}

/// One edit of `setup.edit`. Node paths are child indices from the root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Edit {
    /// Set a property (in place, or added after the last entry).
    SetProp {
        /// The node.
        node: Vec<usize>,
        /// The key.
        key: String,
        /// The value.
        value: EditValue,
    },
    /// Remove a property.
    RemoveProp {
        /// The node.
        node: Vec<usize>,
        /// The key.
        key: String,
    },
    /// Set an argument (`index` = the count adds one).
    SetArg {
        /// The node.
        node: Vec<usize>,
        /// Which.
        index: usize,
        /// The value.
        value: EditValue,
    },
    /// Set the value of a plain value child, adding the child if missing.
    SetChildValue {
        /// The node.
        node: Vec<usize>,
        /// The child's name.
        child: String,
        /// The value.
        value: EditValue,
    },
    /// Insert one node's KDL text.
    AddNode {
        /// The parent (`[]`: top level).
        parent: Vec<usize>,
        /// Where (`null`: last).
        index: Option<usize>,
        /// The node's KDL text.
        text: String,
    },
    /// Remove a node.
    RemoveNode {
        /// The node.
        node: Vec<usize>,
    },
    /// Move a node (`to_parent` as before the move, `index` as after).
    MoveNode {
        /// The node.
        node: Vec<usize>,
        /// The new parent.
        to_parent: Vec<usize>,
        /// Its position there.
        index: usize,
    },
}

/// `setup.edit`'s parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditParams {
    /// The KDL text.
    pub text: String,
    /// The edits, in order.
    pub edits: Vec<Edit>,
}

/// `setup.edit`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditResult {
    /// The new text.
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_method_parses_from_its_name() {
        for m in METHODS {
            let params = match m {
                "setup.read" | "setup.backups" => json!({"id": "printer"}),
                "setup.validate" => json!({"target": "printer"}),
                "setup.write" => json!({"id": "printer", "text": "", "base_hash": null}),
                "setup.delete" => json!({"id": "board:x", "base_hash": "00"}),
                "setup.outline" => json!({"text": "a 1", "kind": "printer"}),
                "setup.edit" => json!({"text": "a 1", "edits": []}),
                "setup.schema" => json!({"kind": "board"}),
                "setup.board_resources" => json!({"board": "btt-skr-mini-e3-v3.0"}),
                "setup.chip_pins" => json!({"chip": "RP2040"}),
                "setup.flash.plan" => json!({"device": "main"}),
                "setup.flash.start" => json!({"device": "main", "plan_hash": "00"}),
                "setup.flash.job" => json!({"since": 3}),
                "setup.flash.cancel" => json!({"job_id": "flash-1"}),
                _ => json!({}),
            };
            let c = SetupCall::parse(m, params).unwrap().unwrap();
            assert_eq!(c.method(), m);
            let again = SetupCall::parse(m, c.params()).unwrap().unwrap();
            assert_eq!(again, c);
        }
        assert!(SetupCall::parse("setup.nope", json!({})).is_none());
        assert_eq!(
            SetupCall::parse("setup.read", json!({}))
                .unwrap()
                .unwrap_err()
                .code,
            ErrorCode::BadRequest
        );
    }

    #[test]
    fn edits_read_as_the_contract_writes_them() {
        let p: EditParams = serde_json::from_value(json!({
            "text": "a 1",
            "edits": [
                {"op": "set-prop", "node": [0], "key": "k", "value": 3},
                {"op": "set-arg", "node": [0], "index": 0, "value": {"raw": "40.0"}},
                {"op": "set-child-value", "node": [0], "child": "c", "value": "s"},
                {"op": "add-node", "parent": [], "index": null, "text": "b 2"},
                {"op": "remove-prop", "node": [0], "key": "k"},
                {"op": "remove-node", "node": [1]},
                {"op": "move-node", "node": [0], "to_parent": [], "index": 0}
            ]
        }))
        .unwrap();
        assert_eq!(p.edits.len(), 7);
        assert_eq!(
            p.edits[1],
            Edit::SetArg {
                node: vec![0],
                index: 0,
                value: EditValue::Raw { raw: "40.0".into() }
            }
        );
        assert_eq!(
            serde_json::to_value(OutlineResult::Nodes { nodes: vec![] }).unwrap(),
            json!({"nodes": []})
        );
    }
}
