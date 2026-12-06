// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The job journal (`docs/daemon-proposal.md`, section 5 and section 15):
//! `job.json` in the data directory, rewritten atomically (a temporary
//! file, synced, then renamed) when the job starts, on every job state
//! change and layer change, and at its end; never on a timer. At start a
//! journal whose job was not in a final state becomes the `last_job` with
//! state `interrupted`. Nothing is ever resumed from it.

use kiseki_api::{JobReport, JobStatus};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

/// The journal format version written.
pub const VERSION: u32 = 1;

/// The state a job restored from an unfinished journal gets.
pub const INTERRUPTED: &str = "interrupted";

/// What `job.json` holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    /// [`VERSION`].
    pub version: u32,
    /// The job's status when written.
    pub status: JobStatus,
    /// Its last output lines (written only with the final state).
    #[serde(default)]
    pub output: Vec<String>,
}

/// Whether a job state is final (the job has ended).
pub fn is_final(state: &str) -> bool {
    matches!(state, "done" | "cancelled" | "failed" | INTERRUPTED)
}

/// Write `j` to `path` atomically: a reader (the next start) finds the
/// old journal or the new one, never a mix.
pub fn write(path: &Path, j: &Journal) -> std::io::Result<()> {
    let text = serde_json::to_vec_pretty(j).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&text)?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The last job a journal at `path` reports: `Ok(None)` without a
/// journal; a job that had not ended becomes [`INTERRUPTED`] (its line,
/// byte, layer and Z as last written). `Err`: unreadable or not a journal
/// (the daemon starts anyway and says so).
pub fn restore(path: &Path) -> Result<Option<JobReport>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let j: Journal = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if j.version != VERSION {
        return Err(format!(
            "{}: journal version {} (this daemon reads {VERSION})",
            path.display(),
            j.version
        ));
    }
    let mut status = j.status;
    if !is_final(&status.state) {
        status.reason = Some(format!(
            "the daemon stopped while the job was {} (not resumed)",
            status.state
        ));
        status.state = INTERRUPTED.into();
        status.waiting = None;
        status.remaining_s = None;
        // Exclusions are not journalled (`docs/exclude-object-proposal.md`
        // section 6): the report says which file was printing.
        status.current_object = None;
        status.excluded_objects.clear();
        status.object_count = 0;
    }
    Ok(Some(JobReport {
        status,
        output: j.output,
        heaters: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: &str) -> JobStatus {
        JobStatus {
            name: "a.gcode".into(),
            state: state.into(),
            id: Some("i-1".into()),
            reason: None,
            line: 120,
            read_line: 150,
            total_lines: Some(900),
            bytes: 4096,
            total_bytes: Some(30_000),
            layer: Some(3),
            progress: Some(0.13),
            z_mm: Some(0.6),
            elapsed_s: 30.0,
            paused_s: 0.0,
            remaining_s: Some(200.0),
            waiting: Some("heating hotend".into()),
            current_object: Some("b".into()),
            excluded_objects: vec!["a".into()],
            object_count: 3,
        }
    }

    fn path(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("kiseki-journal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("job.json")
    }

    #[test]
    fn a_journal_from_before_the_job_id_loads() {
        let p = path("noid");
        write(
            &p,
            &Journal {
                version: VERSION,
                status: status("done"),
                output: Vec::new(),
            },
        )
        .unwrap();
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let st = v["status"].as_object_mut().unwrap();
        assert!(st.remove("id").is_some(), "the fixture writes an id");
        std::fs::write(&p, serde_json::to_string(&v).unwrap()).unwrap();
        let r = restore(&p).unwrap().unwrap();
        assert_eq!(r.status.id, None);
        assert_eq!(r.status.name, "a.gcode");
    }

    #[test]
    fn running_becomes_interrupted_final_stays() {
        let p = path("states");
        assert_eq!(restore(&p).unwrap(), None);
        for st in ["running", "pausing", "paused", "cancelling", "idle"] {
            write(
                &p,
                &Journal {
                    version: VERSION,
                    status: status(st),
                    output: Vec::new(),
                },
            )
            .unwrap();
            let r = restore(&p).unwrap().unwrap();
            assert_eq!(r.status.state, INTERRUPTED, "{st}");
            assert!(r.status.reason.unwrap().contains(st));
            assert_eq!(
                (r.status.line, r.status.bytes, r.status.layer, r.status.z_mm),
                (120, 4096, Some(3), Some(0.6))
            );
            assert_eq!(r.status.waiting, None);
            assert_eq!(
                (
                    r.status.current_object,
                    r.status.excluded_objects,
                    r.status.object_count
                ),
                (None, Vec::new(), 0),
                "{st}"
            );
        }
        write(
            &p,
            &Journal {
                version: VERSION,
                status: status("done"),
                output: vec!["ok".into()],
            },
        )
        .unwrap();
        let r = restore(&p).unwrap().unwrap();
        assert_eq!((r.status.state.as_str(), r.output.len()), ("done", 1));
        assert!(!p.with_extension("json.tmp").exists());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_or_unreadable_is_an_error_not_a_panic() {
        let p = path("corrupt");
        for bad in ["", "{", "{\"version\":1}", "null", "\u{0}\u{1}"] {
            std::fs::write(&p, bad).unwrap();
            assert!(restore(&p).is_err(), "{bad:?}");
        }
        // Review 3a note 7: another version is not read as this one.
        let mut j = Journal {
            version: VERSION + 1,
            status: status("running"),
            output: Vec::new(),
        };
        write(&p, &j).unwrap();
        assert!(restore(&p).unwrap_err().contains("version"));
        j.version = VERSION;
        write(&p, &j).unwrap();
        assert!(restore(&p).is_ok());
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(restore(&p).is_err());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
