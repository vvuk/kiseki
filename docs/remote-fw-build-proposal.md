# Firmware built on another machine: proposal

Status: design (2026-12-14); slices 1a (K-785) and 1b (K-786) built (section 15). Section 2 holds the user's decisions (three
rounds, all 2026-12-14); the rest is PROPOSED. Nothing is open (section
14). Lific: plan K-PLAN-23 (anchor K-784);
slices K-785 (1a), K-786 (1b), K-787 (1c), K-788 (2a), K-789 (2b);
hwtests K-790 (400), K-791 (401).

A printer whose computer cannot build Rust (the Sovol Zero: H717, 1 GB
RAM) gets its firmware from a desktop. The printer stays the only place
the config lives. One file travels each way: a **request zip** (exactly
the inputs of every image of the config) from the printer, an **images
zip** back.

## 1. What it is and is not

| is | is not |
|---|---|
| `ks-fw build-request <config> --out req.zip` on the printer: plans only, no cargo | a way to build without the printer (the desktop never reads the printer config) |
| `ks-fw build req.zip --out images.zip` on a Linux or macOS desktop with Rust | an `--ssh` mode, prebuilt images in release packages, Windows (user, 2026-12-14) |
| `ks-fw import images.zip` on the printer: checked images into `builds/` | a flash: flashing stays `ks-fw flash` (or later a UI button) at the printer |
| the same zips over the daemon API: `ks-fw build --printer URL` | a new permission: the upload is guarded like the rest of the API (section 6.3) |
| a firmware **source id** in the key, independent of host arch and build time | a reproducible-build guarantee (two compilers may make different bytes; section 4.3) |

## 2. User decisions (2026-12-14)

First round:

1. Two ways, both built: plain files, and through the daemon. No `--ssh`
   mode, no prebuilt images in release packages (for now), Windows out of
   scope (Linux and macOS desktops).
2. The printer stays the only place the config lives; the desktop never
   needs the printer config. What travels is a build request: exactly the
   inputs of the build (the saved-image key without its file lines,
   `saved.rs` `key`).
3. `ks-fw build-request <config>` on the printer (plans only, no cargo;
   every device of the config, as `build` without `--device`, K-761).
   Through the daemon: `ks-fw build --printer <url> ...` fetches the
   request from the daemon API, builds, uploads the images; the daemon
   checks them and stores them in its package's `builds/`, so a normal
   `ks-fw flash` uses them.

Second round (answers to the first version of section 14):

4. Source identity: SHA-256 of `fw/`, the crates `fw/` uses and the root
   `Cargo.toml`, computed at run time (section 4.1).
5. Toolchain: not pinned and not in the key; recorded as an `info` line
   only (section 4.3).
6. **No new permission.** Uploading images needs what the rest of the API
   needs: a regular token, or none on loopback (and whatever
   `--disable-web-auth` already allows). The "no scopes" decision of
   2026-12-06 stands (section 6.3).
7. The daemon runs its package's `ks-fw` as a child process.
8. **One file each way.** `ks-fw build-request <config> --out <file>`
   writes one zip with everything every device of the config needs (the
   requests and the board file texts); the desktop runs `ks-fw build
   <request.zip> --out <file>` and gets one zip of the images (ELF/UF2
   and keys); `ks-fw import <images.zip>` takes that file on the printer.
   A request zip is recognised by a manifest entry inside it, not by its
   extension. The daemon path uses the same two zip formats on the wire.
9. Import stores any self-consistent image of this source and `flash`
   decides hit or miss (first-round decision 6, now taking the zip);
   upload limits as proposed (first-round decision 7, adjusted to one
   zip per upload in section 6.2).

Third round:

10. The zip crate is **`zip`** with its default features off and deflate
    on (section 5.2). The size it adds to `ks-fw` and the images' compression
    ratio do not matter (the images travel either way).

## 3. What the code says today

| question | answer (code) | consequence |
|---|---|---|
| Is the options text self-contained? | **No.** Both build scripts load the board file at compile time (`fw/kiseki-fw-stm32/build.rs:44-59`, `fw/kiseki-fw-rp/build.rs:74-87`): the `board` option is an id (`configs/boards/<id>.board.kdl` under the tree) or an **absolute path** for any other board file (`plan::board_option_value`). `Board::load` also reads every `based-on` file from the same directory (`kiseki-board` `load_with_search_path`). The printer config is not read by the build (its facts are in the options). | The request zip carries the text of the board file and of its `based-on` chain; the desktop writes them to one directory and points `board` there. |
| What does the key hold? | The whole `RELEASE` text (`saved.rs:147`), so `target` (host triple) and `built` (timestamp) (`scripts/build-release-package.sh:173-179`). | An x86_64 or macOS package can never hit on an aarch64 printer. Replaced by the source id (section 4). |
| Is the Rust toolchain pinned for `fw/`? | No `rust-toolchain(.toml)`; `rust-version = "1.95"` in `fw/Cargo.toml` is a floor only. `fw/rustc-remap.sh` already makes images independent of the tree's path. | Not in the key (decision 5). |
| What is checked on an image? | `kiseki_flash::image::build_hash` reads `KISEKI_BUILD_HASH` from the ELF; `saved::check` compares it with the plan's and the files with their FNV-64 lines. | Import reuses both (section 5.4). |
| Does `flash` hit a saved image without cargo? | One device: yes (lookup before `run::target_dir`). Every device (`flash_every`, `main.rs:456`): **no**, it asks `cargo metadata` for the target directory first. | Fixed in slice 1b; a printer without cargo must never need it on a hit. |
| macOS | `ks-fw` is built for `aarch64-apple-darwin` by `.github/workflows/release.yml` and packaged with `--bin-dir`. CAN and PICOBOOT flashing are Linux-only (`#[cfg(target_os = "linux")]` in `kiseki-flash`), not needed for building. `fw/check-stack-frames.sh` (run for the F103, the Zero's toolhead) uses `awk`, `sort`, `mktemp`: POSIX as far as read, never run on macOS. | A macOS check of a request build is its own small issue (section 9). |

## 4. Source identity

### 4.1 Definition (decision 4)

**Source id**: SHA-256 (`sha2` is already in the host workspace's lock)
over the firmware source tree, the files sorted by relative path, each
fed as `path \0 length \0 bytes`. The file set:

- root `Cargo.toml` (the crates inherit package fields from it);
- every file under `fw/` except `fw/target/`, `fw/target-*/`, `fw/vendor/`,
  `fw/*.bin`, `**/*.rs.bk` (the `.gitignore` patterns under `fw/`; a test
  keeps the two lists in step);
- every file under `crates/<name>/` (but `target/`) for each `<name>` that
  is a path package of `fw/Cargo.lock` (an entry without `source`) and is
  a directory of `crates/` (today: kiseki-board, -fw-core, -kdl, -link,
  -motion-eval, -proto, -term). This is the set the release script packages
  (`cargo metadata` of `fw/`), read from the lock so a package and a
  checkout compute it alike.

The id is computed by `ks-fw` at run time, in a package and in a checkout
alike, so a checkout needs no `RELEASE` and a desktop checkout can build
for a printer package of the same source. "Dirty" needs no special case:
an edited tree has another id. `RELEASE`'s `id` (with its `-dirty`) stays
the human name shown beside the id in messages.

**Vendored packages.** The release script appends the source replacement
to `fw/.cargo/config.toml`, which would make vendored and unvendored
packages differ. It moves to `kiseki/.cargo/config.toml` (cargo reads the
config files of every ancestor of `fw/`), with `directory = "fw/vendor"`;
`fw/` stays byte-identical to the checkout's. (Slice 1a verifies cargo's
relative-path rule for `[source]` there; the fallback is to stop hashing
that file at the script's marker line.) The vendored crates themselves
are pinned by `Cargo.lock` checksums, so `fw/vendor/` is left out.

`ks-fw source-id [--files]` prints the id (and with `--files` one
`<sha256> <path>` line per file, to diff two machines).

### 4.2 Key format 2 (PROPOSED)

```text
kiseki saved image key 2
source <64 hex>
board <id>
board-file <name> <length> <FNV-64>      one per file of the based-on chain
device <name>
build-hash 0x...
target / crate / profile / cargo-arg* / env DEFMT_LOG=... / frame-check / option*
                                          (as in key 1)
info <text>*                              not compared (section 4.3)
file elf|uf2 <length> <FNV-64>            as in key 1
```

The `release` lines go; `source` and `board-file` come in. A hit needs the
lines up to the first `info` or `file` line equal, as today. Key-1 files
are misses (rebuilt). The `builds/<YYYYMMDD>-<release id>/` directory stays
(local to the printer, sorts by age; nothing on the desktop needs it).

### 4.3 Toolchain (decision 5)

Not pinned, not in the key: the printer computes the key without cargo or
rustc, and on the Zero has neither. Every image's key records
`info rustc <rustc -V>`, `info built-on <host triple>`, `info release
<id>`; import and `flash` print them (`using saved image ... built with
rustc 1.100.1 on x86_64-unknown-linux-gnu`). The flash size budget is
checked by the build wherever it runs, so a compiler that grows the image
past it fails on the desktop, not at flash time.

## 5. Plain files (stage 1)

### 5.1 The two zip formats (PROPOSED)

Both are ordinary zip files (stored or deflate). The **first entry** is a
manifest whose name says what the zip is; `ks-fw` decides by that entry,
never by the file name or extension. Every other entry must be one the
manifest names; nothing else is accepted.

**Request zip** (`ks-fw build-request`, `GET /api/firmware/request`):

| entry | content |
|---|---|
| `KISEKI-BUILD-REQUEST` | `kiseki build request 1`, `source <id>`, `release <id>`, `config <file name>`, then one `request <stem> <device>` line per device and one `skipped <device> <reason>` line per skipped device |
| `requests/<stem>.key` | the device's key 2 up to its last compared line (`<stem>` = `<board>-<device>-<build hash>`, `saved::file_stem`) |
| `boards/<FNV-64 hex>/<name>` | each board file of any device's `based-on` chain, by the digest of its `board-file` line (two devices sharing a file share the entry; two different files of one name do not collide) |

**Images zip** (`ks-fw build <request zip>`, `PUT /api/firmware/images`):

| entry | content |
|---|---|
| `KISEKI-IMAGES` | `kiseki images 1`, `source <id>`, `release <id>` (of the builder), one `image <stem>` line per image |
| `<stem>.key` | the request's key, then `info` lines, then the `file` lines (exactly what `saved::save_in` writes) |
| `<stem>.elf`, `<stem>.uf2` | the files the key's `file` lines name |

Writers put the entries in a fixed order (manifest first, then sorted),
ELFs and UF2s deflated, the rest stored.

### 5.2 The zip crate (decision 10) and the reader's limits (PROPOSED)

As built (section 15, slice 1b and its fix round): `zip` 9.9.0 with the
`zlib-rs` backend, not 2.4.2 and miniz_oxide; the reader checks the
zip's layout itself before the crate parses it.

Crate: **`zip`** (MIT), `default-features = false, features =
["deflate"]`: pure Rust (flate2 with its Rust backend miniz_oxide, which
the workspace already uses through `kiseki-monitor`, plus zopfli,
Apache-2.0); no C code, no encryption or other codecs. Checked on
2026-12-14 with `zip` 2.4.2 in a scratch crate: a write/read round trip
runs on x86_64 Linux, and `cargo check` passes for
`aarch64-unknown-linux-gnu` and `aarch64-apple-darwin`; 35 crates in its
tree, every licence MIT, Apache-2.0, Zlib, 0BSD or Unlicense (alternatives
offered), all MPL-compatible. The narrower `deflate-flate2` feature does
not compile in 2.4.2 (it does not enable the optional `flate2`); slice 1b
takes the then-current release and re-checks.

One reader (`kiseki-fwbuild` module `bundle`) serves the desktop
(request zip) and the printer (images zip, also when the daemon hands an
upload to `ks-fw import`). It never extracts by entry name: entries are
read into memory and written only to paths `ks-fw` makes from the checked
stem. Limits:

| rule | request zip | images zip |
|---|---|---|
| zip file size | 4 MiB | 128 MiB |
| entries | 128 | 64 |
| one entry, uncompressed (counted while reading, the header's size not trusted) | 256 KiB | 16 MiB |
| all entries, uncompressed | 8 MiB | 128 MiB |
| names | only those of section 5.1; each segment `[A-Za-z0-9._-]+`, not `.` or `..`; no leading `/`, no `\`, at most 160 bytes | same |
| duplicate names (also equal ignoring ASCII case) | refused | refused |
| entry types | regular files only: a directory entry, a symlink (Unix mode in the external attributes) or any other type refused | same |
| methods | stored or deflate; encrypted entries refused | same |
| integrity | CRC-32 checked by the crate at the end of each entry; then the key's lengths and FNV-64 digests, the ELF's build hash | same |

A zip breaking any rule is refused whole, naming the rule and the entry.

### 5.3 `ks-fw build-request <config> --out FILE` (printer)

Plans every device as `build` without `--device` does (K-761; same
flags: `--device` to narrow, `--set`, `--features`, `--board-dir`,
`--include-dir`), runs no cargo, writes the request zip to `FILE`
(`--out` required; written to a temporary name and renamed). Simulated
devices are skipped with the reason, in the manifest too. Output ends
with the next steps (copy the file to the desktop, `ks-fw build FILE
--out images.zip`, copy back, `ks-fw import images.zip`).

### 5.4 `ks-fw build <request zip> --out FILE` (desktop)

`build` recognises a request zip by its manifest entry (as it recognises
a test config by its header). Per request, all before any cargo:

1. `source` equal to this tree's id, else refused: "the request is for
   firmware source 3f2a9c… (release v0.3.0 on the printer); this ks-fw
   has 8b1d0e… (release v0.2.1): build with the printer's release".
2. Each board file's length and digest equal to its `board-file` line;
   written to `<target>/kiseki-build/request-boards/<source>-<digest of
   the chain>/<name>` (file names kept: the board id is the file stem and
   is hashed into the must-match word).
3. Plan from the request: the options text with `board` pointing at that
   copy, features and `opt-level` from the cargo arguments, through
   `plan::assemble`. Its key must equal the request's except the `board`
   option line: a `ks-fw` of another release that plans differently is
   caught here, not on the board.
4. After cargo: the ELF's build hash equal to the request's `build-hash`.

Every device is built first; if any fails, no zip is written. Then the
images zip goes to `FILE` (`--out` required, temporary name then rename).

### 5.5 `ks-fw import <images zip>` (printer)

The zip is read under section 5.2's limits. Per image: key format 2;
`source` equal to the package's id (else refused naming both ids and
release ids); every `file` line's length and digest; the ELF's build
hash equal to `build-hash`; the stem equal to `file_stem` of the key's
board, device and build hash. Then each image goes into
`builds/<release>/` in `save`'s order (old key removed, files renamed
into place, key last), with `info imported <UTC time>` (and the
daemon's `info origin ...`, section 6.3) appended. One line per image:
`stored: <stem>` or `refused: <stem>: <reason>`; exit 1 if any was
refused. Import needs a release package (a checkout saves nothing:
refused). It does not read the config (decision 9): an image stored for
a config since changed is a miss at `flash`, which says why.

### 5.6 `ks-fw flash` on a printer without cargo

A hit uses the saved image (today). `flash` without `--device` is changed
to look up before asking cargo for the target directory. A miss where no
`cargo` is on `PATH` is refused before anything is touched:

```text
no saved image of this build (device tool, build hash 0x...): builds/... was
made for another config or options (option heater-pin differs)
and there is no Rust toolchain here. Build it on another machine:
  ks-fw build-request <config> --out req.zip     (then on the desktop: ks-fw build req.zip --out images.zip)
  or from the desktop: ks-fw build --printer http://<this host>
```

The "differs" names the first differing key line when a key of the same
board and device exists.

### 5.7 Where `--out DIR` stays

| command | `--out` |
|---|---|
| `build-request` | `FILE` (the request zip), required |
| `build <request zip>` | `FILE` (the images zip), required |
| `build --printer URL` | optional `FILE`: also keep the images zip that was uploaded (importable by hand) |
| `build <config>` without `--device` (K-761), `build`/`flash`/`debug-run` of one device | `DIR`, unchanged: images built on this machine, not part of this feature |
| `import` | none |

## 6. Through the daemon (stage 2)

### 6.1 How the daemon does it (decision 7)

The daemon runs its package's own `ks-fw` (`<dir of current_exe>/ks-fw`,
package root as `plan::package_root`) as a child process: `build-request
<its config file> --out <tmp file> [--board-dir ...] [--include-dir ...]`
and `import <staged zip> --origin <text>`. One implementation of every
rule above; the daemon links no zip reader, no cargo logic and no
probe-rs. Not run from a package (a checkout): the firmware paths answer
`404` with code `unavailable` "the daemon does not run from a release
package". The child runs under a 60 s limit from `kiseki-time`; over it,
killed and `504`.

The request is made from the config **file** (what `ks-fw flash` reads),
not the daemon's loaded config; a response header says when the file
changed since the last load.

### 6.2 Endpoints (PROPOSED)

| path | what |
|---|---|
| `GET /api/firmware/request` | the request zip (`application/zip`) |
| `PUT /api/firmware/images` | body: an images zip with a `Content-Length`; staged as `<data>/firmware-upload/<random>.zip`, given to `ks-fw import`, removed; answers `{stored: [stem], refused: [{stem, reason}]}` from import's lines |

Limits (decision 9): the body at most 128 MiB (the images zip's limit;
`413` otherwise, unread), the upload path's deadline, one firmware upload
at a time (a second answers `429`), staging under the daemon's data
directory (never the package) and emptied at start. Everything inside
the zip is checked by `ks-fw import` under section 5.2's limits.

### 6.3 Who may upload, and the threat model (decision 6)

No new permission: the firmware paths are `/api/` paths like the others
and take the same check (`docs/daemon-front-door-proposal.md` section 3,
"no scopes", 2026-12-06): a regular token, none on a loopback bind
without `--require-token`, and whatever `--disable-web-auth` already
allows.

Plainly: **any token holder (and, on a loopback bind without
`--require-token` or under `--disable-web-auth`, any local or reaching
client) can stage an image** into `builds/`. The next `ks-fw flash` of
that config on the printer uses it if its key matches, and that image
then drives the heaters and motors. The protection is the same as for
the rest of the API, under the same threat model (a trusted intranet;
the token stops accidents and casual access, not a hostile device): a
token holder can already heat and move the printer. What stays: nothing
is flashed by the upload; flashing is a local `ks-fw flash` with its
pre-checks; the key must match the printer's own plan exactly; and
provenance is shown: the daemon passes `--origin "daemon token NAME from
ADDR"`, stored as an `info` line and printed by `flash` (`using saved
image ... uploaded through the daemon by token NAME from ADDR`). Log:
`info` "firmware: N images stored (token NAME, ADDR)".

### 6.4 `ks-fw build --printer URL` (desktop)

`URL` is `http://host[:port]` (port 8780 when left out); `https://` is
refused with "no TLS in the daemon: use ssh -L and http://localhost:PORT".
`--token-file FILE` (the first line, trimmed: the convention of `ks
monitor`). Steps: `GET` the request zip (`401` named with the remedy);
source ids compared before anything builds (section 5.4); every device
built; if any fails, nothing is uploaded; then one `PUT` of the images
zip, and the daemon's per-image result printed with the command to run
at the printer (`ks-fw flash <config>`). `--out FILE` keeps a copy of
the zip. The client is a plain HTTP/1.1 exchange over `TcpStream` (as
`ks-moonraker` already does toward the daemon); no new dependency.

The user gets a token on the printer as for any client: `ks-printer token
add --config CONFIG desktop`, printed once, saved to a file on the
desktop. On a loopback-only daemon, `ssh -L` and no token.

## 7. Fault, stop, host loss, restart

| event | behaviour |
|---|---|
| build fails on the desktop | no images zip; with `--printer` nothing uploaded |
| zip cut short or damaged in the copy | the reader refuses it whole (CRC, central directory, limits); nothing stored |
| zip with a foreign or crafted entry (traversal, symlink, duplicate, oversize) | refused whole before anything is written (section 5.2) |
| two imports of the same image | `save`'s order (key last, per-process temporary names): never a key paired with another build's file |
| printer config edited after the request | the stored image is a miss at `flash`, which names the differing line |
| desktop on another release, same firmware source | builds (the source id matches; step 3 of 5.4 checks the plan is the same) |
| desktop on another source | refused before cargo, both ids named |
| daemon restart during an upload | the staged file is removed at start; the client sees a connection error and says "upload again" |
| print running | allowed: request and import touch files only; nothing reaches a device until `flash` |
| `ks-fw` child hangs | killed at 60 s, `504`, staged file removed |

No device, heater or motor is touched by anything here; `flash`'s
pre-checks and identity check are unchanged.

## 8. Testing

All in-process, no hardware; no virtual-time machine run is involved
except the daemon's server tests, which use the existing test server.

| what | where |
|---|---|
| source id: same id for a checkout tree and a staged package of it (vendored and not); an edited file, an added file, a lock change change it; `target/` and `vendor/` do not | `kiseki-fwbuild` unit tests on temp trees |
| key 2: hit, miss on each line, key 1 is a miss, `info` lines ignored | `saved.rs` tests (extended) |
| zip reader: each rule of section 5.2 with a crafted zip (`../x`, absolute name, backslash, symlink and directory entries, duplicate and case-duplicate names, an entry larger than its header says, too many entries, an unknown entry, a wrong manifest, encryption, a truncated file); detection by manifest with a misleading extension | `kiseki-fwbuild` `bundle` tests (zips built by the test with the `zip` writer and by hand-edited bytes) |
| request round trip: `build-request` of `configs/printers/sovol-zero.kdl` and of a config with its own board file and a `based-on` chain; the desktop plan's key equals the request's but the board line; tampered board text refused; other source refused | `kiseki-fwbuild` tests with a fake package (as K-737's) |
| desktop build of a request | one real cargo build of a request zip for a small image (slow list, or a request round trip for one test config in `scripts/check-fw.sh`) |
| import: each refusal, stored files and key, a cut-short zip | `kiseki-fwbuild` tests with fake ELFs carrying a build hash |
| `flash` without cargo: hit for every device, the miss message | fake package, `PATH` without cargo |
| daemon: token rule as for other `/api/` paths, body limit, one upload at a time, staging cleared, child timeout, `--origin` passed | `kiseki-printer` integration tests with a fake `ks-fw` (a trait over the child runner) |
| `--printer` client against an in-process server | `kiseki-fwbuild` test with a fake HTTP responder |
| macOS | a request build on a macOS runner (section 9) |
| real board | hwtest 400 (files), 401 (daemon): Sovol Zero |

## 9. macOS

Nothing in the design assumes Linux; the `zip` crate checks for
`aarch64-apple-darwin` (section 5.2). The package exists already. What is
not known: whether `ks-fw build` of a request (cargo, `rustc-remap.sh`,
`llvm-tools.sh`, `check-stack-frames.sh` with BSD `awk`) works there. One
small issue: a `workflow_dispatch` job on `macos-latest` that builds a
request zip for the Zero's toolhead (F103: runs the frame check) and main
board, and the fixes it needs. Not large.

## 10. Where this differs from older text

- `fw/README.md` "Saved builds" and `saved.rs` module docs: the key holds
  the whole `RELEASE` text; here it holds the source id and the board
  files (section 4.2). The "Not covered: an edit of the package's own
  `fw/` sources" gap closes. Pointer added in `fw/README.md`.
- `scripts/build-release-package.sh`: the vendored source replacement
  moves out of `fw/.cargo/config.toml`.
- `docs/daemon-front-door-proposal.md` section 3 is unchanged: no scopes
  (decision 6).

## 11. Costs

| item | cost |
|---|---|
| source id | 254 files, about 5 MB today (fw/ 3.1 MB without target, the seven crates 1.9 MB, measured on this checkout); SHA-256 of that: tens of ms on a desktop, unmeasured on the Zero's computer (expected well under 1 s); once per `ks-fw` run that needs it |
| request zip | per device the key (about 2 KB) plus the board files (a few KB to about 20 KB) |
| images zip | the ELFs (an H7 image with debug info is 5.4 MB, measured), deflated; a Zero zip about 10 MB at most |
| daemon | no new thread or crate; two child processes per use; one staged zip at most |
| flash, RAM, wire, device CPU | none: no device or protocol change |

## 12. Build plan

| slice | what | crates | size (rough) |
|---|---|---|---|
| 1a | source id, `ks-fw source-id`, key format 2 (`source`, `board-file`, `info` lines), vendored config moved, docs | kiseki-fwbuild, kiseki-board (list the `based-on` chain's files), scripts | 400 lines |
| 1b | the two zip formats and the reader (`zip` crate), `build-request`, `build` of a request zip, `import`, `flash` without cargo on a hit for every device and the miss message, user guide | kiseki-fwbuild, docs | 1 200 lines |
| 1c | macOS check of a request build (CI job), fixes | .github, fw scripts | small |
| 2a | daemon: `GET /api/firmware/request`, `PUT /api/firmware/images`, staging, the child runner, `--origin` | kiseki-printer, kiseki-api, kiseki-fwbuild (`--origin`), docs | 600 lines |
| 2b | `ks-fw build --printer`, `--token-file`, user guide | kiseki-fwbuild, docs | 450 lines |
| hw | hwtest 400 after 1b, hwtest 401 after 2b (Sovol Zero) | | |

1a lands first (it changes the shared key); 1b next (the formats); 1c and
2a can then run in parallel; 2b after 2a.

## 13. Hardware tests

- **hwtest 400** (K-790): on a desktop (x86_64 Linux package of release
  R), build the request zip the Zero's package of R wrote; import the
  images zip on the Zero; `ks-fw flash` of the Zero's config uses both
  saved images with no cargo on the Zero and both boards boot and
  identify.
- **hwtest 401** (K-791): the same through the daemon: `ks-fw build
  --printer`, then `ks-fw flash` on the Zero.

## 14. Decisions needed from the user

None open: every question is answered (section 2, decisions 1 to 10).

## 15. As built

### Slice 1a (K-785)

- **Source id**: `crates/kiseki-fwbuild/src/source.rs` (`compute`,
  `excluded`), exactly the file set and feed of 4.1 (no domain prefix
  before the first path). The lock's path packages are read by line from
  `fw/Cargo.lock` (no TOML parser). A symbolic link to a file counts as
  the file; one to a directory is refused (none in the tree). A tree
  without `fw/Cargo.lock` or the root `Cargo.toml` has no id. A test keeps
  the exclusions in step with the root `.gitignore`'s lines that apply
  under `fw/` (an unknown one fails it). This checkout: 258 files, about
  0.1 s for `ks-fw source-id` (debug build).
- **When it is computed**: once per `ks-fw` run that looks up or saves
  (a package's `build`/`flash`/`debug-run`, `build` and `flash` without
  `--device`). In a package whose id cannot be computed, a one-device
  run warns and saves nothing (as without `RELEASE`); `build`/`flash`
  without `--device` fail (they need it for the keys).
- **`ks-fw source-id [--files]`**: listed in the help beside `build` and
  `flash`; prints the id, then with `--files` one `<sha256> <path>` line
  per file.
- **Key format 2** (`saved.rs`): as 4.2. `board-file` lines come from
  `kiseki_board::Board::files` (the board file, then its `based-on` chain,
  looked up in the file's own directory as the build scripts' `Board::load`
  does), computed when the key is made (not stored in the plan). `info`
  lines: `rustc <version>` and `built-on <host>` from one `rustc -vV` run
  in `fw/` (left out when it fails), `release <id>` in a package. A lookup
  compares the lines up to the first `info` or `file` line and names the
  reason of a miss: "saved by a ks-fw with key format 1, this one reads
  format 2", "built from firmware source <12 hex>, this tree is <12 hex>",
  "the board file <name> differs", "option <name> differs", "its key has
  a line this build has not: ...". A hit prints `using saved image ...
  (built with rustc ... on ...)`. `Release` keeps `dir` and `id` (the
  text is no longer part of the key).
- **`builds/` naming**: unchanged, `builds/<YYYYMMDD>-<release id>/` (4.2).
  A package rebuilt the same day under the same id now hits its images
  when the source is the same (the key had the whole RELEASE text before).
- **Vendoring**: `scripts/build-release-package.sh` writes the source
  replacement to the package root's `.cargo/config.toml` with
  `directory = "fw/vendor"`; `fw/.cargo/config.toml` stays the checkout's.
  Verified 2026-12-15 with real packages (x86_64, `--bin-dir` of debug
  host programs): the checkout, the vendored and the `--no-vendor` package
  had the same id; in the vendored package `ks-fw build --board
  btt-ebb36-v1.2` built offline (`CARGO_NET_OFFLINE=true`, an empty
  `CARGO_HOME`), the id was the same after the build, and `flash --dry-run`
  used the saved image. The fallback (stop hashing at a marker) was not
  needed.
- Not in 1a: the zips, `build-request`, `import`, `flash` without cargo
  for every device (K-786 and later).

### Slice 1a fix round (K-785)

- Crates are found by manifest directory (`crates/*/Cargo.toml` names the
  package), as the release script does; a path package of the lock found
  neither under `fw/` nor there is an error.
- A symbolic link that does not resolve is left out of the id (checked
  before the exclusions are applied), so an editor's lock file or a
  dangling `fw/target` no longer fails `ks-fw`. Skipped in a package too,
  so both agree.
- In a checkout the walk hashes the files on disk: untracked and ignored
  files under `fw/` and the crates count (a false miss for a developer,
  never a false hit). A test compares this checkout's hashed set with the
  VCS file list (`jj file list`, else `git ls-files`), which is the
  release script's rule, and the `.gitignore` test now treats unanchored
  patterns as applying under `fw/`.
- Every package ships the root `.cargo/config.toml` (a comment only under
  `--no-vendor`), so unpacking over a vendored package replaces the
  source replacement.
- Limitations kept: the saved `.uf2` is made by `kiseki-uf2`, outside the
  id (flashing remakes it from the ELF; K-786 may regenerate on a hit);
  cargo configuration outside the tree (`$CARGO_HOME/config.toml`,
  ancestors' `.cargo/config.toml`) is in neither key nor id (not covered,
  for K-786); the id is computed before cargo runs, so an edit during a
  build is saved under the earlier id.

### Slice 1b (K-786)

- **Modules**: `crates/kiseki-fwbuild/src/bundle.rs` (the reader, the
  writer, the two formats: `Request`, `Images`) and `remote.rs`
  (`make_request`, `plan_request`, `image_of`, `import`); the commands in
  `main.rs` (`write_request`, `build_from_request`, `import_zip`).
  `saved.rs` gained `store` (save's order for any files), `key_text`,
  `with_info`, `built_files`, `board_files`, `stem_of`.
- **Command line**: since K-775 every input is a flag, so the request is
  made with `ks-fw build-request [--config FILE] [--device NAME]
  [--board-dir ..] [--include-dir ..] [--set ..] [--features ..] --out
  FILE` (without `--config` the default config, as `build`); `--board` and
  `--test-config` refused. `ks-fw build <zip> --out FILE`: the one
  positional `build` takes is a file that starts as a zip
  (`PK\3\4`); its first entry then decides (an images zip is refused
  with "import it"); every other input flag is refused with it; `--out` is
  required. A positional that is not a zip is the stray INPUT refusal as
  before. `ks-fw import FILE [--origin TEXT]`. `build-request` and
  `import` are listed in the help after `build` and `flash`.
- **Manifests**: `release` is the package's `RELEASE` id, `checkout`
  from a checkout. The request's `config` line is the file name only.
- **Reader**: as 5.2. The type checks come before the name check, so a
  directory entry is named as one. The crate refuses an exact duplicate
  name in its central directory (checked with `has_duplicate_names`) and
  an entry that inflates beyond its header's size; our own count (each
  entry, the total) and the header-versus-read comparison stand behind
  that. The writer reads its own zip back under the limits before it is
  written (a request over 4 MiB is refused at `build-request`). The zip is
  written to a temporary name beside `--out`, then renamed.
- **Crate**: `zip` 9.9.0 (the current release on 2026-12-15), default
  features off, `deflate`, which in 9.x is zopfli plus flate2 with the
  `zlib-rs` backend (pure Rust, Zlib licence) rather than miniz_oxide.
  New crates in the host lock: zip, zlib-rs, zopfli, typed-path,
  constant_time_eq, zeroize, bumpalo, getrandom 0.4, rand_core 0.10;
  licences MIT, Apache-2.0, Zlib, CC0/MIT-0/Apache, Unlicense/MIT
  alternatives, all MPL-compatible. `cargo check -p kiseki-fwbuild` passes
  for `aarch64-unknown-linux-gnu` and `aarch64-apple-darwin` (compile
  only).
- **Desktop build**: all of 5.4. The request's devices are all planned
  (and the board files written) before cargo runs; the source id is
  compared before cargo is asked even for its target directory. A
  `ks-fw` of a package building a request saves nothing in its own
  `builds/`. The images carry the request's key (the printer's `board`
  line), then this machine's `info` lines.
- **Import**: all of 5.5. Additionally refused: a key whose compared,
  `info` and `file` lines are out of order, a `file` line named twice, a
  UF2 in the zip the key does not name. A refused image writes nothing;
  the others are stored. The message of another source names both ids
  and the release of the image (its `info release`, else the zip's) and
  of the package.
- **`flash` without cargo**: as 5.6, for one device and for every device.
  The refusal has no `--printer` line until slice 2b. In a checkout with
  no cargo the old "cannot run cargo" error stays (a checkout saves
  nothing). `flash` of a hit shows `imported <time>` (and the origin) after
  the compiler.
- **K-785 review finding 5** (the saved `.uf2` comes from `kiseki-uf2`,
  outside the source id): on a hit, `--out DIR` makes the UF2 again from
  the saved ELF instead of copying the saved one (flashing already made
  it from the ELF). Import still checks the zip's `.uf2` against its key's
  `file` line and stores it.
- **K-785 review finding 6** (cargo configuration outside the tree):
  every saved or built key records each such file
  (`$CARGO_HOME`'s or `~/.cargo`'s `config.toml`/`config`, and
  `.cargo/config.toml`/`config` in every directory above the tree) as an
  `info cargo-config <path>` line, not compared; `ks-fw build <request>`
  names them in a warning. Their content is not read or hashed: they
  stay outside the key (not covered).
- **Tests**: `tests/bundle.rs` (every reader rule with a crafted zip,
  both formats' round trip), `tests/remote.rs` (two fake packages of one
  source: request, desktop build with a cargo stand-in, import, `flash
  --dry-run` from the saved images with no cargo, and the refusal once
  they are gone; another source refused before cargo; the wrong zip for
  each command and `import` in a checkout; each import refusal; a custom
  board file outside `configs/` with a `based-on` base planned to the
  same key; one real cargo build of such a request, in the slow list).
  `scripts/check-fw-config.sh` writes the request of every representative
  config.
- Not run on a printer: hwtest 400 (K-790) covers it.

### Slice 1b fix round (K-786)

- **Layout before the crate** (review finding 1): the reader reads the
  zip's end record itself, from the last 22 bytes of the file (no zip
  comment, nothing after it). Its entry count must be within 128 and its
  central-directory size within count x (46 + 160 + 128) bytes before
  anything else is read; a zip64 end record is read for those two
  numbers, then refused (`ks-fw` never writes zip64). Then the central
  directory, which must end where the end record starts, is walked
  (no zip64 sizes, no file comments, extra fields of at most 128 bytes);
  the first name gives the kind, and the file size and count are checked
  against that kind's limits. From a file (`bundle::read`), all of this
  runs on the file with seeks, so a file over its kind's size is refused
  before it is read into memory (a request zip is read only up to 4 MiB),
  and a hostile end record costs a few hundred bytes of reading: a 127 MiB
  file whose end record claims 2.6 million entries is refused without reading it
  (the test bounds the peak memory's growth at 8 MiB; it took 2.9 s and
  545 MiB before). Peak memory
  of a read is the file (at most its kind's limit) plus the entries (at
  most the kind's total). The `zip` crate then parses the same bytes and
  must see the same records (count, names, offsets, sizes, CRCs).
- **Local headers** (review finding 7): each entry's local header must
  follow the previous entry's data directly (the first at offset 0, the
  last entry's data ending where the central directory starts), and agree
  with its central record on name, flags, method, CRC and both sizes; no
  data descriptor. So data before the zip (a prepended ELF), between
  entries, shared by two records or after the end record is refused, and
  no name a tool such as `unzip` would see differs from the checked one.
- **Manifests** (review findings 2, 3): a request naming one image or one
  device twice is refused. A manifest holding a control character (C0,
  DEL, C1; `\n` ends lines and is the only one taken, so a CRLF manifest is
  refused) or an invisible format character (directional overrides and
  isolates, zero-width characters, the byte order mark, soft hyphen) is
  refused: its fields are shown by `build` and `import`. Device names are
  not otherwise restricted (the config does not restrict them). The writer
  turns such characters in a skipped reason or the config's file name into
  spaces and reads its own zips back through the format parsers, so it
  never writes a zip the reader refuses.
- **Imported keys** (review finding 4): `import` drops any `info imported`
  and `info origin` line of the zip's key and writes its own, so `flash`
  shows the real import time and origin.
- **No cargo and a building flag** (review finding 5): with no cargo,
  `flash --force-rebuild` (one device or every device) and `flash --out
  DIR` without `--device` give the no-toolchain refusal saying that the
  flag always builds and to leave it out to flash saved images; before,
  every device's line wrongly said no image was saved, and one device with
  `--force-rebuild` fell through to cargo's spawn error. One device with
  `--out` still uses a saved image (it copies it out), as before.
- **Every device saved** (review finding 6): when every image is saved,
  `flash` flashes the very files its one lookup found; it never looks up
  again, so a plan made without cargo's target directory never reaches
  cargo (a vanished entry would be refused, not built). Not reproduced by
  a test: the window is inside one process.
- **`$CARGO`** (review finding 8): a bare name (no path separator) is
  looked up in `PATH`, as the command that runs it does.

### Slice 2a (K-788)

- **Where**: `crates/kiseki-printer/src/firmware.rs` (finding `ks-fw`, the
  child runner, staging, the chunked decoder) and `server::firmware` (the
  route, after the token check of every `/api/` path). The wire types are
  in `kiseki-api`: `FIRMWARE_REQUEST_PATH`, `FIRMWARE_IMAGES_PATH`,
  `MAX_FIRMWARE_UPLOAD` (128 MiB), `FirmwareImport`, `FirmwareRefused`,
  `ToolRun`, `FirmwareToolError`, and two new error codes, `unavailable`
  (`404`) and `timeout` (`504`) (the web types and fixture follow).
  `kiseki-fwbuild` is unchanged (`import --origin` was there since 1b).
- **Finding `ks-fw`** (6.1): `<dir of current_exe>/ks-fw` when the
  directory above holds `fw/Cargo.toml` and `configs/` (the rule of
  `plan::package_root`, repeated in `firmware::locate_tool`: the daemon
  does not link `kiseki-fwbuild`). No package or no `ks-fw` there (a
  checkout): both paths `404` with code `unavailable`. One-shots
  (`run`, `exec`) serve no firmware paths.
- **Request**: `ks-fw build-request --config <the daemon's config file,
  canonical> [--board-dir D].. [--include-dir D].. --out
  <data>/firmware-upload/request-<pid>-<n>-<random>.zip`; the zip read back
  (at most 4 MiB, `ks-fw`'s own request limit) and removed; `200`
  `application/zip` with `Content-Disposition: attachment;
  filename="request.zip"`. One request at a time, `GET` and `HEAD` alike
  (its own atomic slot, apart from the upload's; another is `429`
  `busy`): at most one request child and 4 MiB of buffer at once. A failed
  run is `500` `io` with the run. The
  response header for a config file changed since the last load (6.1) is
  **not built**: the request is always made from the file on disk.
- **Upload**: `PUT` only; `Content-Length` or `Transfer-Encoding: chunked`
  (decoded by `firmware::Chunked`: extensions and trailers dropped, lines
  of at most 1 KiB, malformed `400`); both at once, another transfer
  coding or neither `400`. A `Content-Length` over the limit is `413`
  unread; the limit is also counted on the bytes received while they are
  written (a chunked body is refused at the byte that passes it), and only
  the announced length is read. One upload at a time (an atomic slot taken
  before any body is read; a second `429` `busy`, unread). `Expect:
  100-continue` answered. The body must arrive within the G-code upload's
  deadline for the declared `Content-Length` (60 s plus 1 s per 100 kB);
  a chunked body declares none and gets the deadline for 128 MiB (about
  22 min). A sign (`+`) or any non-digit in a `Content-Length`, or
  non-hex in a chunk size, is `400`. Staged with
  `create_new` as `<data>/firmware-upload/images-<pid>-<n>-<random>.zip`
  (directory mode 0700), not `fsync`ed (read at once through the page
  cache, deleted after: durability is not wanted, and a 128 MiB sync would
  compete with a print's reads on an SD card), then `ks-fw import <file> --origin
  <text>`. The staged file is removed when the upload ends however it ends
  (the slot's drop), and every file in the directory at start.
- **Origin text**: `daemon token NAME from IP` (the name of a valid token
  the request carried, also on a port that needs none), else `daemon
  without a token from IP`.
- **Answers**: `200` with `{stored, refused: [], tool: {exit, stderr}}` when
  `ks-fw` exited 0; `422` with the same shape when it named any image but
  exited otherwise (some refused); `400` `bad-request` with the run
  (`{code, message, tool}`) when it named none (the zip refused whole: the
  message ends with its last standard-error line); `504` `timeout` with the
  run; `500` `io` when it cannot be started. Events: `info` "firmware: N
  images stored (token NAME|no token, IP, SIZE bytes)", `warn` with ", M
  refused" or "an upload was refused".
- **Children**: `std::process::Command` (no shell), stdin null, `NO_COLOR=1`,
  the daemon's working directory and environment; polled every 20 ms on
  the real `kiseki_time` clock, killed at 60 s or when the server shuts
  down (`Server::shutdown` does not wait for a child; the request then
  answers `503` `unavailable`) (the direct child only: a
  grandchild of a hung `ks-fw` is not stopped; its pipes are then not waited
  for beyond 2 s). The first 64 KiB of standard output and of standard
  error are kept; the rest is read and dropped. Exit status `None` when
  killed or ended by a signal.
- **Tests**: `kiseki-printer` `tests/integration/firmware.rs` with a
  stand-in `ks-fw` (a shell script): the request's arguments and staged
  `--out`, an upload's `--origin` and the bytes `ks-fw` saw, `422` with
  stored and refused, the limit by header, by chunked bytes and a lying
  `Content-Length` both ways, a second upload `429` while the first is
  sending, a second request (GET and HEAD) `429` while the first runs,
  shutdown killing a 30 s child at once, a `+` in a length or chunk size
  `400`, nothing staged after success, refusal, failure, timeout (a
  0.5 s limit) and a restart, the token rule on a port bound off loopback
  (`401` before `ks-fw` runs; the token's name in the origin), `404
  unavailable`; unit tests for the decoder, the import lines and
  `locate_tool`. `kiseki-fwbuild` `tests/remote.rs`
  `the_daemon_serves_the_request_and_imports_the_images`: the real `ks-fw`
  in a printer package behind a real daemon server: the request zip reads
  as the Ender's request, a desktop package builds it (cargo stand-in), the
  upload stores both images with the origin line, and `flash --dry-run`
  without cargo uses them (about 1.3 s).
- Not run on a printer: hwtest 401 (K-791), after slice 2b.

### Slice 2b (K-789)

- **Where**: `crates/kiseki-fwbuild/src/daemon.rs` (the client: the URL,
  the token file, one HTTP exchange, the answers explained) and `main.rs`
  `build_for_printer`. The build is `build_request`, the one function
  `build <request zip>` also runs (split out of `build_from_request`; it
  takes the zip as read and the line that ends a failure: "no images zip
  was written" or "nothing was uploaded"). `kiseki-api` and `serde_json`
  moved from dev to normal dependencies of `kiseki-fwbuild` (the answer
  types); no new crate.
- **Command line**: `ks-fw build --printer URL [--token-file FILE] [--out
  FILE]`. URL is `[http://]HOST[:PORT][/]` (port 8780 when left out,
  `[v6]` brackets taken); a path, a user, port 0 or a sign is refused;
  `https://` refused with the `ssh -L` advice (6.4). `--token-file`
  requires `--printer`; the token is the first line, trimmed, as `ks
  monitor` reads it (no environment variable: `ks` has none). Any input
  flag (`--config`, `--device`, `--board-dir`, ...) or positional with
  `--printer` is refused: the daemon's request names what to build.
- **Exchange**: plain HTTP/1.1 over `TcpStream`, one request per
  connection (`Connection: close`), `Authorization: Bearer` when a token
  is given. Connect 10 s per address, each read or write 90 s (the
  daemon's child runs up to 60 s first), the whole answer 120 s from
  the end of the request (a peer that drips bytes is given up on), the
  name lookup 10 s (std has none: it runs on a thread that is left to
  finish); these are socket timeouts, not clock waits. The host is a
  name (`A-Za-z0-9._-`) or a bracketed IPv6 address without a zone (a
  `%zone` is refused: it would not resolve and does not belong in a
  `Host` header); an interim `1xx` head is skipped; a malformed or
  repeated `Content-Length` is refused. The answer: head at most 64 KiB, body by its
  `Content-Length` (a transfer coding is refused), at most 4 MiB for the
  request (the request zip's own limit) and 1 MiB for the upload's JSON; a
  short body is "cut short: try again". A refusal the daemon sends before
  reading the body (`401`, `413`, `429`) is read even when the body's
  write fails.
- **Steps**: `GET` the request; the bytes read by `bundle::read_bytes`
  (an images zip refused); `build_request` (source compared before cargo,
  both ids named; every device built); `--out` written; one `PUT` of the
  images zip with a `Content-Length`; `200`/`422` printed as `stored:` /
  `refused:` lines, exit 1 when any refused; then "next, on the printer:
  ks-fw flash --config <the daemon's config, NAME> uses them (no cargo)".
- **Answers explained** (`daemon::explain`): `401` (without a token: how
  to make one and `--token-file FILE`; with one: not one of the daemon's,
  `ks-printer token list` / `token add`), `403`, `404 unavailable` (not a
  release package: run it from one, or build there with `cargo fw`),
  another `404` (no firmware paths: not a daemon, or an older one), `413`,
  `429` (request or upload busy: try again), `503` (shutting down), `504`
  and `500` with the daemon's `ks-fw` standard error, `400` on the upload
  (the zip refused whole, nothing stored); the daemon's message is quoted
  in each.
- **Tests**: `daemon.rs` unit tests (URLs, the answer reader, each
  explanation, the upload result); `tests/remote.rs`:
  `build_printer_fetches_builds_and_uploads` (a real daemon with the real
  `ks-fw` of a printer package on a port that needs a token: no token and a
  wrong one refused with the remedy before cargo; with it both images
  stored with the token's origin, the `--out` copy, `flash --dry-run` on
  the printer without cargo uses them), `build_printer_explains_a_daemon_
  without_a_package` (a real daemon with no firmware paths: `404
  unavailable`), `build_printer_explains_busy_and_refuses_another_source`
  (an in-process responder: `429` on the request and on the upload, a
  request of another source refused before cargo with nothing uploaded,
  `https://` and input flags refused).
- **Not built**: the macOS check (1c). Not run on a printer: hwtest 401
  (K-791).
