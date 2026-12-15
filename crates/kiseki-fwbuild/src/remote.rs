// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Firmware built on another machine (`docs/remote-fw-build-proposal.md`
//! section 5): the request a printer makes ([`make_request`]), the plans a
//! desktop makes of it ([`plan_request`]) and the images zip it returns
//! ([`image_of`]), and the printer's import of that zip ([`import`]). The
//! zips themselves are [`crate::bundle`]'s.
//!
//! The request holds each device's saved-image key up to its last compared
//! line ([`crate::saved::key`]) and the board files of its `based-on`
//! chain. The desktop writes those files to one directory of its own,
//! points the `board` option there and plans the build again through
//! [`crate::plan::assemble`]; the key it gets must be the request's but for
//! the `board` option line, so a `ks-fw` that plans differently is caught
//! before cargo runs. The images go back with the request's own key (the
//! printer's `board` line), so the printer's `flash` finds them.

use crate::args::Args;
use crate::bundle::{self, Image, Images, Request, RequestDevice};
use crate::plan::{Plan, Where};
use crate::saved;
use kiseki_board::build_options::{BuildOptions, OptionKey};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The release a zip's manifest names for this tree: the package's
/// `RELEASE` id, else `checkout`.
pub fn release_name(release: Option<&saved::Release>) -> String {
    release.map_or_else(|| "checkout".to_string(), |r| r.id.clone())
}

/// The request of every planned device (`None`: skipped, with why) of the
/// printer config `config` (its file name goes in the manifest), for a
/// tree of firmware source `source`.
pub fn make_request(
    plans: &[(String, Result<Plan, String>)],
    source: &str,
    release: &str,
    config: &str,
) -> Result<Request, String> {
    let mut devices = Vec::new();
    let mut skipped = Vec::new();
    let mut boards = BTreeMap::new();
    for (name, p) in plans {
        let p = match p {
            Ok(p) => p,
            Err(why) => {
                skipped.push((name.clone(), why.clone()));
                continue;
            }
        };
        let key = saved::key(source, p).map_err(|e| crate::printer::naming(name, e))?;
        for (file, bytes) in saved::board_files(&p.board_file)? {
            if !bundle::is_segment(&file) {
                return Err(format!(
                    "device `{name}`: the board file name `{file}` cannot travel in a request \
                     (only letters, digits, `.`, `_` and `-`): rename it"
                ));
            }
            boards.insert(format!("{}/{file}", bundle::hex_digest(&bytes)), bytes);
        }
        devices.push(RequestDevice {
            stem: saved::file_stem(p),
            device: name.clone(),
            key,
        });
    }
    let config = bundle::one_line(config);
    Ok(Request {
        source: source.to_string(),
        release: release.to_string(),
        config,
        devices,
        skipped,
        boards,
    })
}

/// The refusal of a request (or image) made from another firmware
/// source, naming both ids and releases.
pub fn other_source(
    what: &str,
    theirs: &str,
    their_release: &str,
    ours: &str,
    our_release: &str,
) -> String {
    format!(
        "{what} firmware source {theirs} (release {their_release}); this ks-fw has {ours} \
         (release {our_release}): use a ks-fw of the same firmware source (the same release \
         as the printer's; `ks-fw source-id` prints it)"
    )
}

/// One device of a request as the desktop builds it.
#[derive(Clone, Debug)]
pub struct DesktopPlan {
    /// The device's name.
    pub device: String,
    /// The request's stem (`saved::file_stem`).
    pub stem: String,
    /// The plan, its `board` option pointing at the desktop's copy of the
    /// board files.
    pub plan: Plan,
    /// The request's key: what the image's key starts with.
    pub request_key: String,
}

/// The plans of every device of `req` on this tree (`at`, with cargo's
/// target directory), before anything builds: the firmware source the same
/// as this tree's (`source`), each board file written to
/// `<target>/kiseki-build/request-boards/<source>-<chain digest>/<name>`,
/// the options of the request with `board` pointing at that copy, and the
/// key of the plan equal to the request's but for the `board` option line.
pub fn plan_request(
    req: &Request,
    source: &str,
    release: &str,
    at: &Where,
) -> Result<Vec<DesktopPlan>, String> {
    if req.source != source {
        return Err(other_source(
            "the request is for",
            &req.source,
            &format!("{} on the printer", req.release),
            source,
            release,
        ));
    }
    let target = at
        .target_dir
        .clone()
        .unwrap_or_else(|| at.repo.join("fw/target"));
    req.devices
        .iter()
        .map(|d| {
            plan_device(req, d, source, at, &target)
                .map_err(|e| crate::printer::naming(&d.device, e))
        })
        .collect()
}

fn plan_device(
    req: &Request,
    d: &RequestDevice,
    source: &str,
    at: &Where,
    target: &Path,
) -> Result<DesktopPlan, String> {
    let key = &d.key;
    let k_source = bundle::key_field(key, "source").unwrap_or_default();
    if k_source != source {
        return Err(format!(
            "its key is for firmware source {k_source}, not the request's {}",
            req.source
        ));
    }
    let chain: Vec<(&str, u64, &str)> = key.lines().filter_map(bundle::board_file_line).collect();
    if chain.is_empty() {
        return Err("its key names no board file".into());
    }
    let chain_digest = bundle::hex_digest(
        key.lines()
            .filter(|l| l.starts_with("board-file "))
            .collect::<Vec<_>>()
            .join("\n")
            .as_bytes(),
    );
    let dir = request_boards_dir(target).join(format!(
        "{}-{chain_digest}",
        source.get(..16).unwrap_or(source)
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, _, digest) in &chain {
        let bytes = req
            .boards
            .get(&format!("{digest}/{name}"))
            .ok_or_else(|| format!("the request has no board file {name} ({digest})"))?;
        let to = dir.join(name);
        // Written only when it differs: cargo's build script watches it.
        if std::fs::read(&to).ok().as_ref() != Some(bytes) {
            std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }
    let board_file = dir.join(chain[0].0);
    let board = kiseki_board::Board::load(&board_file)
        .map_err(|e| format!("board file {} does not load:\n{e}", board_file.display()))?;
    let options_text: String = key
        .lines()
        .filter_map(|l| l.strip_prefix("option "))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut options = BuildOptions::parse(Path::new("request"), &options_text)
        .map_err(|e| format!("the request's options do not read:\n{e}"))?;
    options.set(OptionKey::Board, board_file.display().to_string());
    let mut args = Args::default();
    let mut cargo_args = key.lines().filter_map(|l| l.strip_prefix("cargo-arg "));
    if cargo_args.any(|a| a == "--features") {
        args.features = cargo_args
            .next()
            .unwrap_or_default()
            .split(',')
            .skip(1)
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect();
    }
    let mut plan = crate::plan::assemble(
        &args,
        at,
        board_file.clone(),
        &board,
        options,
        Some(d.stem.clone()),
        Vec::new(),
    )?;
    plan.flash.device = bundle::key_field(key, "device").map(str::to_string);
    let ours = saved::key(source, &plan)?;
    let strip = |k: &str| -> String {
        k.lines()
            .filter(|l| !l.starts_with("option board "))
            .map(|l| format!("{l}\n"))
            .collect()
    };
    if strip(&ours) != strip(key) {
        return Err(format!(
            "this ks-fw plans the request differently ({}): build it with the printer's release",
            saved::differs(&strip(&ours), &strip(key))
        ));
    }
    if saved::file_stem(&plan) != d.stem {
        return Err(format!(
            "the request's name {} is not its key's {}",
            d.stem,
            saved::file_stem(&plan)
        ));
    }
    Ok(DesktopPlan {
        device: d.device.clone(),
        stem: d.stem.clone(),
        plan,
        request_key: key.clone(),
    })
}

/// The image of a desktop plan once cargo built it: the ELF (with the
/// request's build hash) and the UF2, with the request's key, `info` and
/// `file` lines.
pub fn image_of(dp: &DesktopPlan, info: &[String]) -> Result<Image, String> {
    let files = saved::built_files(&dp.plan)?;
    let key = saved::key_text(&saved::with_info(dp.request_key.clone(), info), &files);
    let mut elf = None;
    let mut uf2 = None;
    for (ext, bytes) in files {
        match ext {
            "elf" => elf = Some(bytes),
            _ => uf2 = Some(bytes),
        }
    }
    Ok(Image {
        stem: dp.stem.clone(),
        key,
        elf: elf.ok_or("no ELF built")?,
        uf2,
    })
}

/// What [`import`] did with one image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Stored under its stem.
    Stored(String),
    /// Refused: the stem and why.
    Refused(String, String),
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outcome::Stored(s) => write!(f, "stored: {s}"),
            Outcome::Refused(s, why) => write!(f, "refused: {s}: {why}"),
        }
    }
}

/// Store every image of `images` that checks out into `dir` (a package's
/// `builds/<release>/`), each with the `info` lines `extra` appended (and
/// any `info imported` or `info origin` line of the zip's key dropped):
/// key format 2; the firmware source this package's (`source`; `release`
/// its id, for the message); the stem the key's board, device and build
/// hash give; every `file` line's length and digest; the ELF's build hash
/// the key's. Then [`saved::store`]'s order. The config is not read: an
/// image for a config since changed is a miss at `flash`.
pub fn import(
    dir: &Path,
    source: &str,
    release: &str,
    images: &Images,
    extra: &[String],
) -> Vec<Outcome> {
    images
        .images
        .iter()
        .map(|img| {
            match check_image(img, source, release, &images.release).and_then(|(head, files)| {
                saved::store(dir, &img.stem, &saved::with_info(head, extra), files)
            }) {
                Ok(_) => Outcome::Stored(img.stem.clone()),
                Err(why) => Outcome::Refused(img.stem.clone(), why),
            }
        })
        .collect()
}

/// The checks of [`import`] on one image: its key's compared and `info`
/// lines, and its files.
fn check_image(
    img: &Image,
    source: &str,
    release: &str,
    zip_release: &str,
) -> Result<(String, saved::Files), String> {
    let mut lines = img.key.lines();
    let first = lines.next().unwrap_or_default();
    let want = format!("kiseki saved image key {}", saved::KEY_FORMAT);
    if first != want {
        return Err(match first.strip_prefix("kiseki saved image key ") {
            Some(n) => format!(
                "key format {n}; this ks-fw reads format {}",
                saved::KEY_FORMAT
            ),
            None => "not a saved-image key".into(),
        });
    }
    let mut head = format!("{first}\n");
    let mut file_lines = Vec::new();
    let mut part = 0; // 0 compared, 1 info, 2 file
    for l in lines {
        let p = if l.starts_with("file ") {
            2
        } else if l.starts_with("info ") {
            1
        } else {
            0
        };
        if p < part || l.chars().any(char::is_control) {
            return Err(format!("its key is out of order at `{l}`"));
        }
        part = p;
        // The zip's own `info imported` and `info origin` lines are not
        // kept: this import writes its own (`flash` shows them).
        let ours = ["info imported", "info origin"].iter().any(|t| {
            l.strip_prefix(t)
                .is_some_and(|r| r.is_empty() || r.starts_with(' '))
        });
        if p == 2 {
            file_lines.push(l);
        } else if !ours {
            head.push_str(l);
            head.push('\n');
        }
    }
    let field = |tag: &str| {
        bundle::key_field(&head, tag).ok_or_else(|| format!("its key has no `{tag}` line"))
    };
    let theirs = field("source")?;
    if theirs != source {
        let their_release = bundle::key_field(&head, "info release").unwrap_or(zip_release);
        return Err(other_source(
            "built from",
            theirs,
            their_release,
            source,
            release,
        ));
    }
    let hash_text = field("build-hash")?;
    let hash = hash_text
        .strip_prefix("0x")
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("its key's build-hash `{hash_text}` does not read"))?;
    let stem = saved::stem_of(field("board")?, field("device")?, hash);
    if stem != img.stem {
        return Err(format!("its key is for {stem}"));
    }
    let mut files: saved::Files = Vec::new();
    for l in &file_lines {
        let (ext, bytes) = match l.split(' ').nth(1) {
            Some("elf") if !files.iter().any(|f| f.0 == "elf") => ("elf", &img.elf),
            Some("uf2") if !files.iter().any(|f| f.0 == "uf2") => (
                "uf2",
                img.uf2
                    .as_ref()
                    .ok_or("its key names a UF2 the zip does not hold")?,
            ),
            _ => return Err(format!("its key has the line `{l}`")),
        };
        if saved::file_line(ext, bytes) != format!("{l}\n") {
            return Err(format!("the {ext} file is not the one its key names"));
        }
        files.push((ext, bytes.clone()));
    }
    if !files.iter().any(|f| f.0 == "elf") {
        return Err("its key names no ELF".into());
    }
    if img.uf2.is_some() && !files.iter().any(|f| f.0 == "uf2") {
        return Err("the zip holds a UF2 its key does not name".into());
    }
    let h = kiseki_flash::image::build_hash(&img.elf)
        .map_err(|e| format!("the ELF has no build identity: {e}"))?;
    if h != hash {
        return Err(format!(
            "the ELF carries build hash {h:#018x}, its key says {hash:#018x}"
        ));
    }
    Ok((head, files))
}

/// The time now in UTC, `YYYY-MM-DDTHH:MM:SSZ` (the `info imported` line).
pub fn utc_now() -> String {
    // A wall-clock stamp written into a file, not a wait or a timeout.
    #[allow(clippy::disallowed_methods)]
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    utc(secs)
}

/// `secs` after the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from a day count (proleptic Gregorian, era of 400 years).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Where a request's board files go on the desktop (for tests and
/// messages): the directory [`plan_request`] writes.
pub fn request_boards_dir(target: &Path) -> PathBuf {
    target.join("kiseki-build/request-boards")
}

#[cfg(test)]
mod tests {
    #[test]
    fn utc_dates() {
        assert_eq!(super::utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(super::utc(1_797_316_269), "2026-12-15T06:31:09Z");
    }
}
