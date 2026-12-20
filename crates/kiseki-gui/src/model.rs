// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The model: a state document turned into the text the screens show
//! (the `Printer` global of `ui/model.slint`).
#![forbid(unsafe_code)]

use kiseki_api::{HeaterState, StateDoc, Summary};
use slint::{Model as _, ModelRc, SharedString, VecModel};

use crate::defaults::Choices;
use crate::msg::Extra;
use crate::ui;

/// Read a state document (a JSON file, as `ks-tui`'s fixtures).
pub fn read_doc(path: &std::path::Path) -> Result<StateDoc, String> {
    let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))
}

/// The printer's name: the config file's name without its extension,
/// else "Kiseki".
pub fn printer_name(doc: &StateDoc) -> String {
    std::path::Path::new(&doc.config.file)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Kiseki")
        .to_string()
}

/// What a heater is, as the web decides it: the toolhead's heater
/// (`hotend`, its config name, from the toolhead's relation) the hotend;
/// by its name, `bed` or `plate` the bed, `chamber` or `enclosure` the
/// chamber.
pub fn heater_role(name: &str, hotend: Option<&str>) -> ui::HeaterRole {
    let n = name.to_lowercase();
    if Some(name) == hotend {
        ui::HeaterRole::Hotend
    } else if n.contains("bed") || n.contains("plate") {
        ui::HeaterRole::Bed
    } else if n.contains("chamber") || n.contains("enclosure") {
        ui::HeaterRole::Chamber
    } else {
        ui::HeaterRole::Other
    }
}

/// A duration for people: "1:12" (hours and minutes) from an hour,
/// "28 min" under an hour, "44 s" under a minute.
pub fn duration(s: f64) -> String {
    if !s.is_finite() || s < 0.0 {
        return "–".into();
    }
    let s = s.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

/// A temperature with one decimal and the degree sign.
fn temp(t: Option<f64>) -> String {
    t.map_or("–".into(), |t| format!("{t:.1}°"))
}

/// A whole temperature without the sign.
fn temp_short(t: Option<f64>) -> String {
    t.map_or("–".into(), |t| format!("{t:.0}"))
}

fn target(t: f64) -> String {
    if t > 0.0 {
        format!("{t:.0}")
    } else {
        "off".into()
    }
}

fn heater_view(h: &HeaterState, i: usize, hotend: Option<&str>) -> ui::HeaterView {
    ui::HeaterView {
        name: h.name.as_str().into(),
        temp: temp(h.temp).into(),
        temp_short: temp_short(h.temp).into(),
        target: target(h.target).into(),
        target_short: if h.target > 0.0 {
            format!("{:.0}°", h.target).into()
        } else {
            "off".into()
        },
        role: heater_role(&h.name, hotend),
        index: i as i32,
        key: h.name.as_str().into(),
        power: format!("{:.0}%", (h.duty * 100.0).clamp(0.0, 100.0)).into(),
    }
}

fn fact(lead: &str, value: String, tail: String) -> ui::Fact {
    ui::Fact {
        lead: lead.into(),
        value: value.into(),
        tail: tail.into(),
    }
}

/// Put `rows` in the model `current`: row by row, changing only the rows
/// that differ, when it already has as many rows (so the screens redraw
/// only those); else a new model. Returns the model to set, if new.
fn update<T: Clone + PartialEq + 'static>(current: ModelRc<T>, rows: Vec<T>) -> Option<ModelRc<T>> {
    if let Some(m) = current.as_any().downcast_ref::<VecModel<T>>()
        && m.row_count() == rows.len()
    {
        for (i, r) in rows.into_iter().enumerate() {
            if m.row_data(i).as_ref() != Some(&r) {
                m.set_row_data(i, r);
            }
        }
        return None;
    }
    Some(ModelRc::new(VecModel::from(rows)))
}

/// Fill the screens' model from a state document; `hotend`: the active
/// toolhead's heater (`Extra::hotend`), which takes the hotend's colour.
pub fn apply(doc: &StateDoc, hotend: Option<&str>, p: &ui::Printer<'_>) {
    p.set_name(printer_name(doc).into());

    let mut heaters: Vec<ui::HeaterView> = doc
        .heaters
        .iter()
        .enumerate()
        .map(|(i, h)| heater_view(h, i, hotend))
        .collect();
    let chips: Vec<ui::HeaterView> = heaters.iter().take(2).cloned().collect();
    let n = heaters.len();
    heaters.extend(doc.sensors.iter().enumerate().map(|(i, s)| ui::HeaterView {
        name: s.name.as_str().into(),
        temp: temp(s.temp).into(),
        temp_short: temp_short(s.temp).into(),
        target: "sensor".into(),
        target_short: "".into(),
        // A sensor is never a toolhead's heater.
        role: heater_role(&s.name, None),
        index: (n + i) as i32,
        key: SharedString::new(),
        power: SharedString::new(),
    }));
    if let Some(m) = update(p.get_heaters(), heaters) {
        p.set_heaters(m);
    }
    if let Some(m) = update(p.get_chips(), chips) {
        p.set_chips(m);
    }

    let job = doc.job.as_ref();
    p.set_has_job(job.is_some());
    p.set_paused(matches!(doc.summary, Summary::Paused));
    let progress = job.and_then(|j| j.progress).unwrap_or(0.0).clamp(0.0, 1.0);
    let pct = (progress * 100.0).floor() as u32;
    p.set_progress(progress as f32);
    p.set_percent(pct.to_string().into());

    let left = job.and_then(|j| j.remaining_s).map(duration);
    let (state, short, tone) = match doc.summary {
        Summary::ConfigError => ("Config error".to_string(), "Config error", ui::Tone::Fault),
        Summary::NoDevice => ("No device".into(), "No device", ui::Tone::Off),
        Summary::Connecting => ("Connecting".into(), "Connecting", ui::Tone::Busy),
        Summary::Idle => ("Ready".into(), "Ready", ui::Tone::Ok),
        Summary::Printing => (
            match &left {
                Some(l) => format!("Printing · {pct}% · {l} left"),
                None => format!("Printing · {pct}%"),
            },
            "Printing",
            ui::Tone::Busy,
        ),
        Summary::Paused => (format!("Paused · {pct}%"), "Paused", ui::Tone::Warn),
        Summary::Faulted => ("Halted".into(), "Halted", ui::Tone::Fault),
        Summary::Shutdown => ("Shut down".into(), "Shut down", ui::Tone::Off),
    };
    p.set_state_text(state.into());
    p.set_state_short(short.into());
    p.set_tone(tone);

    if let Some(j) = job {
        p.set_job_name(j.name.as_str().into());
        let (f1, small) = match (j.layer, j.total_lines) {
            (Some(l), _) => (
                fact("Layer", l.to_string(), String::new()),
                format!("layer {l}"),
            ),
            (None, Some(t)) => (
                fact("Line", j.line.to_string(), format!("of {t}")),
                format!("line {} / {t}", j.line),
            ),
            (None, None) => (
                fact("Line", j.line.to_string(), String::new()),
                format!("line {}", j.line),
            ),
        };
        p.set_fact_1(f1);
        p.set_fact_small(small.into());
        p.set_fact_2(match j.z_mm {
            Some(z) => fact("Z", format!("{z:.2}"), "mm".into()),
            None => fact("", String::new(), String::new()),
        });
        p.set_elapsed(duration(j.elapsed_s).into());
        p.set_remaining(left.unwrap_or_else(|| "–".into()).into());
        // The finishing time needs the local clock and time zone: the
        // session brings them.
        p.set_ends_at("–".into());
    } else {
        p.set_job_name(SharedString::new());
    }

    let (title, note) = match (&doc.summary, &doc.machine) {
        (Summary::Faulted, Some(m)) => ("Halted".to_string(), m.reason.clone().unwrap_or_default()),
        (Summary::Idle, _) => (
            "Ready".to_string(),
            match &doc.last_job {
                Some(r) => format!("Last job: {} ({})", r.status.name, r.status.state),
                None => "No job".to_string(),
            },
        ),
        (_, _) => (
            short.to_string(),
            doc.last_error.clone().unwrap_or_default(),
        ),
    };
    p.set_idle_title(title.into());
    p.set_idle_note(note.into());

    let z = doc.gcode_offset.z;
    p.set_z_offset(format!("{}{:.3}", if z < 0.0 { "−" } else { "" }, z.abs()).into());
    p.set_position(position(doc).into());
    let m = doc.machine.as_ref();
    let pos = |i: usize| {
        m.and_then(|m| m.position[i])
            .map_or("–".to_string(), |v| format!("{v:.2}"))
    };
    let homed = |i: usize| m.is_some_and(|m| m.homed[i]);
    p.set_pos_x(pos(0).into());
    p.set_pos_y(pos(1).into());
    p.set_pos_z(pos(2).into());
    p.set_homed_x(homed(0));
    p.set_homed_y(homed(1));
    p.set_homed_z(homed(2));
}

/// The part fan's set duty, percent, from the state.
pub fn fan_percent(doc: &StateDoc, extra: &Extra) -> Option<f64> {
    let name = &extra.part_fan.as_ref()?.name;
    doc.fans
        .iter()
        .find(|f| &f.name == name)
        .map(|f| (f.set_duty * 100.0).round())
}

/// What the objects add to the state: the factors and the part fan.
pub fn apply_extra(doc: Option<&StateDoc>, extra: &Extra, p: &ui::Printer<'_>) {
    let pct = |v: Option<f64>| v.map_or("–".to_string(), |v| format!("{v:.0}%"));
    p.set_speed(pct(extra.factors.map(|f| f.0)).into());
    p.set_flow(pct(extra.factors.map(|f| f.1)).into());
    p.set_fan(pct(doc.and_then(|d| fan_percent(d, extra))).into());
}

/// The settings' values the screens show: presets, steps.
pub fn choices(c: &Choices, p: &ui::Printer<'_>) {
    let presets: Vec<ui::PresetView> = c
        .presets
        .iter()
        .map(|x| ui::PresetView {
            label: x.name.as_str().into(),
            detail: format!("{:.0}° / {:.0}°", x.hotend, x.bed).into(),
        })
        .collect();
    p.set_preheats(ModelRc::new(VecModel::from(presets)));
    let steps = |v: &[f64]| {
        ModelRc::new(VecModel::from(
            v.iter()
                .map(|x| SharedString::from(format!("{x}")))
                .collect::<Vec<_>>(),
        ))
    };
    p.set_jog_steps(steps(&c.jog_steps));
    p.set_e_steps(steps(&c.e_steps));
    p.set_e_speed(format!("{} mm/s", kiseki_api::JOG_E_SPEED).into());
    p.set_z_step(format!("step {} mm", c.z_step).into());
}

/// Before the daemon has ever answered: the state says so, and Home
/// shows why the last attempt failed.
pub fn waiting(p: &ui::Printer<'_>, why: Option<&str>) {
    p.set_state_text("Waiting for ks-printer".into());
    p.set_state_short("Waiting".into());
    p.set_tone(ui::Tone::Off);
    p.set_has_job(false);
    p.set_idle_title("Waiting for ks-printer".into());
    p.set_idle_note(why.unwrap_or("").into());
}

/// The connection was lost: the state says so; every value stays as it
/// was last known (drawn in the secondary colour by the screens).
pub fn lost(p: &ui::Printer<'_>) {
    p.set_state_text("Disconnected".into());
    p.set_state_short("Disconnected".into());
    p.set_tone(ui::Tone::Off);
}

/// "X 30.00  Y 20.00  Z 4.00" with "?" for an axis not homed.
fn position(doc: &StateDoc) -> String {
    let Some(m) = &doc.machine else {
        return "–".into();
    };
    ["X", "Y", "Z"]
        .iter()
        .enumerate()
        .map(|(i, a)| match (m.position[i], m.homed[i]) {
            (Some(v), true) => format!("{a} {v:.2}"),
            (Some(v), false) => format!("{a} {v:.2}?"),
            (None, _) => format!("{a} –"),
        })
        .collect::<Vec<_>>()
        .join("   ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(44.4), "44 s");
        assert_eq!(duration(28.0 * 60.0 + 5.0), "28 min");
        assert_eq!(duration(72.0 * 60.0), "1:12");
        assert_eq!(duration(-1.0), "–");
        assert_eq!(duration(f64::NAN), "–");
    }

    #[test]
    fn roles_as_the_web() {
        // The hotend is the toolhead's heater, whatever its name; a
        // heater named `hotend` that is not the toolhead's is not.
        assert_eq!(heater_role("melt", Some("melt")), ui::HeaterRole::Hotend);
        assert_eq!(heater_role("hotend", Some("melt")), ui::HeaterRole::Other);
        assert_eq!(heater_role("e1", None), ui::HeaterRole::Other);
        assert_eq!(heater_role("heater_bed", None), ui::HeaterRole::Bed);
        assert_eq!(heater_role("Chamber", None), ui::HeaterRole::Chamber);
        assert_eq!(heater_role("mcu", None), ui::HeaterRole::Other);
    }

    #[test]
    fn temperatures() {
        assert_eq!(temp(Some(245.06)), "245.1°");
        assert_eq!(temp(None), "–");
        assert_eq!(target(0.0), "off");
        assert_eq!(target(60.0), "60");
    }
}
