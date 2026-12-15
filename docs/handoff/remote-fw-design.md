# Handoff: firmware built on another machine (design pass)

Branch/bookmark `remote-fw-design` (workspace `../kiseki-ws-remote-fw-design`),
not landed. Docs only, no code; no checks run (nothing they build changed).
Revised the same day after the user's second round of answers.

Files: `docs/remote-fw-build-proposal.md` (new), `AGENTS.md` (proposals
table), `docs/dev/12-status.md` ("Design only" row), `docs/decisions.md`
(the user's decisions of 2026-12-14, both rounds, "Boards, firmware
build, flashing"), a pointer in `fw/README.md` (Saved builds).
`docs/daemon-front-door-proposal.md` is unchanged (no scopes stands).

Lific: plan K-PLAN-23 "Firmware built on another machine", anchor K-784
(epic). Slices: K-785 1a source id + key 2 (todo), K-786 1b zip formats,
reader, build-request / build of a request zip / import / flash without
cargo, K-787 1c macOS check, K-788 2a daemon endpoints (module host),
K-789 2b `ks-fw build --printer`. Hwtests K-790 (hwtest 400, files) and
K-791 (hwtest 401, daemon), also steps of K-PLAN-11 (Sovol Zero).
Blocks: 785 -> 786 -> {787, 788, 790}; 788 -> {789, 791}; 789 -> 791.

## User decisions (2026-12-14)

Round 1: two ways (files, daemon), no `--ssh`, no prebuilt images,
Windows out; config only on the printer, a build request travels; the
command names. Round 2: source id = SHA-256 of fw/, the crates fw/ uses,
root Cargo.toml; toolchain not in the key (info line); **no new token
permission** (upload guarded like the rest of the API; any token holder
can stage an image, said plainly in section 6.3); the daemon runs its
package's `ks-fw` as a child; **one zip each way** (request zip, images
zip, recognised by a manifest entry; same zips on the daemon wire);
import does not read the config; upload limits as proposed.

## Findings from the code

- The build is **not** self-contained in the options text: both
  `build.rs` load the board file (id under the tree, or an absolute path
  for a user's own board) and its `based-on` chain. The request zip
  carries those files.
- The key's `RELEASE` text (target triple, timestamp) makes cross-arch
  hits impossible: replaced by the source id (about 254 files, 5 MB).
- The vendored package edits `fw/.cargo/config.toml`; proposed move of the
  source replacement to `kiseki/.cargo/config.toml` (cargo's relative-path
  rule there NOT verified; fallback given).
- `flash` without `--device` asks `cargo metadata` before the saved-image
  lookup (`main.rs` `flash_every`): fixed in 1b.
- Zip crate: `zip` 2.4.2 (MIT), `default-features = false, features =
  ["deflate"]` (flate2/miniz_oxide, zopfli; all pure Rust, licences MIT,
  Apache-2.0, Zlib, 0BSD, Unlicense options). Scratch crate: round trip
  runs on x86_64 Linux; `cargo check` passes for aarch64-unknown-linux-gnu
  and aarch64-apple-darwin (check only, not linked or run there). The
  narrower `deflate-flate2` feature does not compile in 2.4.2.

## Decisions needed from the user

None. Round 3 (2026-12-14): the `zip` crate (default features off,
deflate); `ks-fw` size and ELF compression ratio do not matter.

## Slice plan

| slice | issue | what | size |
|---|---|---|---|
| 1a | K-785 | source id, `ks-fw source-id`, key 2, vendored config moved | ~400 lines |
| 1b | K-786 | zip formats and reader, `build-request`, `build <request.zip>`, `import`, flash without cargo | ~1 200 lines |
| 1c | K-787 | macOS request build in CI, fixes | small |
| 2a | K-788 | `GET /api/firmware/request`, `PUT /api/firmware/images`, child runner, `--origin` | ~600 lines |
| 2b | K-789 | `ks-fw build --printer` | ~450 lines |

## Not verified

- Cargo's handling of a relative `[source] directory` in `kiseki/.cargo/config.toml`.
- Hash time on the Zero's computer; macOS build of a request; the `zip`
  crate linked and run on aarch64 or macOS (checked only).
- That nothing besides the board files is read at compile time was
  checked by reading both `build.rs` files, not by an instrumented build.
