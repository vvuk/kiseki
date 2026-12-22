// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a plugin keeps: its directory (`ext.data_dir`) and the values of
//! its object (`ext.state.set`), which last as long as its program runs.

use super::*;
use kiseki_api::ext::{EXT_STATE_MAX, ExtDataDirResult, ExtStateSetParams};
use kiseki_config::macros::Type;

/// `ext.state.set`s that a plugin may send at once, and per second after
/// that: every one can make the daemon publish its state.
const SET_BURST: f64 = 50.0;
const SET_RATE: f64 = 20.0;

/// By plugin.
pub(in crate::core) type Values = BTreeMap<String, Given>;

/// What one plugin gave.
pub(in crate::core) struct Given {
    values: BTreeMap<String, Value>,
    left: f64,
    at: Instant,
}

/// The fields of `p`'s object, `null` for one without a value.
pub(super) fn values(s: &Shared, p: &PluginConfig) -> BTreeMap<String, Value> {
    let g = lock(&s.plugin_values);
    let given = g.get(&p.name);
    let fields = p.manifest.object.iter().flatten();
    fields
        .map(|f| {
            let v = given.and_then(|g| g.values.get(&f.name));
            (f.name.clone(), v.cloned().unwrap_or_default())
        })
        .collect()
}

/// `ext.state.set` of the plugin `p`, whose host is the client `c`: all of
/// the values or none.
pub(super) fn set(
    s: &Shared,
    p: &PluginConfig,
    c: ClientId,
    v: ExtStateSetParams,
) -> Result<Value, ApiError> {
    let refuse = |code, m: String| Err(ApiError::new(code, format!("ext.state.set: {m}")));
    let fields: Vec<_> = p.manifest.object.iter().flatten().collect();
    for (name, v) in &v.values {
        let Some(f) = fields.iter().find(|f| f.name == *name) else {
            let known: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
            let m = format!(
                "the manifest's object declares no field `{name}` (it has: {})",
                known.join(", ")
            );
            return refuse(ErrorCode::Refused, m);
        };
        let ok = match f.ty {
            Type::Number => v.is_number(),
            Type::Bool => v.is_boolean(),
            Type::Str => v.is_string(),
        };
        if !ok && !v.is_null() {
            let m = format!("`{name}` is a {} in the manifest, not {v}", f.ty.name());
            return refuse(ErrorCode::Refused, m);
        }
    }
    // Again, right before it takes them: its command may have been given up
    // since the call was let in, and the print gone on.
    if let Err(why) = super::given_up(&s.sessions.lock(), c) {
        return refuse(ErrorCode::Cancelled, why);
    }
    let now = s.clock.now();
    {
        // Held: a host that has gone meanwhile leaves nothing behind.
        let hosts = lock(&s.hosts);
        if hosts.attached.get(&p.name).is_none_or(|a| a.client != c) {
            return refuse(ErrorCode::State, "the program has ended".into());
        }
        let mut g = lock(&s.plugin_values);
        let g = g.entry(p.name.clone()).or_insert_with(|| Given {
            values: BTreeMap::new(),
            left: SET_BURST,
            at: now,
        });
        let more = now.saturating_duration_since(g.at).as_secs_f64() * SET_RATE;
        (g.left, g.at) = ((g.left + more).min(SET_BURST), now);
        if g.left < 1.0 {
            let m = format!("too often (at most {SET_RATE} a second)");
            return refuse(ErrorCode::Busy, m);
        }
        let mut all = g.values.clone();
        all.extend(v.values);
        let len = serde_json::to_string(&all).map_or(usize::MAX, |t| t.len());
        if len > EXT_STATE_MAX {
            let m = format!("{len} bytes in all, at most {EXT_STATE_MAX}");
            return refuse(ErrorCode::Refused, m);
        }
        g.left -= 1.0;
        g.values = all;
    }
    s.kick();
    to_value(&Ack {})
}

/// `ext.data_dir`: `<state directory>/plugins/<name>`, made if it is not
/// there.
pub(super) fn data_dir(s: &Shared, p: &PluginConfig) -> Result<Value, ApiError> {
    let fail = |m: String| ApiError::new(ErrorCode::Refused, format!("ext.data_dir: {m}"));
    let root = s
        .plugin_data
        .as_ref()
        .ok_or_else(|| fail("this daemon has no state directory".into()))?;
    let dir = root.join(&p.name);
    let made = std::fs::create_dir_all(&dir).and_then(|()| dir.canonicalize());
    let dir = made.map_err(|e| fail(format!("{}: {e}", dir.display())))?;
    let dir = dir
        .into_os_string()
        .into_string()
        .map_err(|d| fail(format!("{d:?} is not UTF-8")))?;
    to_value(&ExtDataDirResult { dir })
}
