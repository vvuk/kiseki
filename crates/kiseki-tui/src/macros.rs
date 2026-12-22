// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The console line of a macro call (a port of the web page's
//! `macroLine` in `web/src/lib/control/controls.ts`, same rules, same
//! messages): numbers are read by the one parser within the parameter's
//! `min` and `max` and written as typed; booleans are `true` or `false`;
//! strings are always quoted (`\"` and `\\` escaped). An empty value is
//! left out (the macro's default applies); a required one left empty is
//! refused.

use crate::numbers::{Empty, NumSpec, parse_num};
use kiseki_api::{MacroInfo, MacroParamInfo};

/// The field spec of a number parameter (the web's `macroSpec`): its
/// `min` and `max` when they are numbers, signed, empty left out.
pub fn macro_spec(p: &MacroParamInfo) -> NumSpec {
    let n = |v: &Option<String>, d: f64| {
        v.as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|x| x.is_finite())
            .unwrap_or(d)
    };
    NumSpec {
        label: p.name.clone(),
        unit: "",
        min: n(&p.min, f64::NEG_INFINITY),
        max: n(&p.max, f64::INFINITY),
        min_exclusive: false,
        signed: true,
        empty: Empty::Absent,
    }
}

/// One parameter as written in the line (`None`: left out), or why not.
fn arg(p: &MacroParamInfo, v: &str) -> Result<Option<String>, String> {
    let t = v.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match p.ty.as_str() {
        "number" => parse_num(t, &macro_spec(p)).map(|_| Some(t.to_string())),
        "bool" => match t {
            "true" | "false" => Ok(Some(t.to_string())),
            _ => Err(format!("{}: true or false", p.name)),
        },
        _ => Ok(Some(format!(
            "\"{}\"",
            v.replace('\\', "\\\\").replace('"', "\\\"")
        ))),
    }
}

/// The console line calling `m` with `vals` (one per parameter, in
/// order), or why not: a required parameter left empty, a value of the
/// wrong kind.
pub fn macro_line(m: &MacroInfo, vals: &[String]) -> Result<String, String> {
    let mut parts = vec![m.name.clone()];
    for (i, p) in m.params.iter().enumerate() {
        let v = vals.get(i).map_or("", String::as_str);
        match arg(p, v)? {
            None if p.required => return Err(format!("{} is required", p.name)),
            None => {}
            Some(a) => parts.push(format!("{}={a}", p.name)),
        }
    }
    Ok(parts.join(" "))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn param(name: &str, ty: &str, required: bool) -> MacroParamInfo {
        MacroParamInfo {
            name: name.into(),
            ty: ty.into(),
            default: None,
            min: Some("0".into()),
            max: Some("10".into()),
            required,
            description: None,
        }
    }

    fn mac() -> MacroInfo {
        MacroInfo {
            name: "SAY".into(),
            description: String::new(),
            visible: true,
            group: None,
            params: vec![
                param("N", "number", true),
                param("TEXT", "string", false),
                param("LOUD", "bool", false),
            ],
            plugin: None,
            during_job: false,
        }
    }

    /// The cases of the web page's `macroLine`.
    #[test]
    fn the_line_follows_the_web_page() {
        let m = mac();
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            macro_line(&m, &v(&["", "", ""])).unwrap_err(),
            "N is required"
        );
        assert_eq!(macro_line(&m, &v(&["3", "", ""])).unwrap(), "SAY N=3");
        assert_eq!(
            macro_line(&m, &v(&["3", "a \"b\" \\c", "true"])).unwrap(),
            "SAY N=3 TEXT=\"a \\\"b\\\" \\\\c\" LOUD=true"
        );
        assert!(
            macro_line(&m, &v(&["11", "", ""]))
                .unwrap_err()
                .contains("0 to 10")
        );
        assert!(
            macro_line(&m, &v(&["1,5", "", ""]))
                .unwrap_err()
                .contains("point")
        );
        assert_eq!(
            macro_line(&m, &v(&["1", "", "yes"])).unwrap_err(),
            "LOUD: true or false"
        );
        // A string is sent as typed, spaces and a leading dash kept.
        assert_eq!(
            macro_line(&m, &v(&["1", " -x y ", ""])).unwrap(),
            "SAY N=1 TEXT=\" -x y \""
        );
    }
}
