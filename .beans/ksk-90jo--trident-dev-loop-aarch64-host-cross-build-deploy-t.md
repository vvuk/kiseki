---
# ksk-90jo
title: 'Trident dev loop: aarch64 host cross-build, deploy to the CM5, remote cargo runner, nextest archive'
status: completed
type: feature
priority: normal
created_at: 2026-12-06T01:28:17Z
updated_at: 2026-12-06T01:56:36Z
---

Development on the Trident host (Pi CM5 'bigfoot', aarch64, Debian 12, glibc 2.36, 4 GiB RAM, 16 GB eMMC): nothing is built on the Pi. Host binaries are cross-built here with cargo-zigbuild for aarch64-unknown-linux-gnu.2.36, deployed with rsync into versioned directories next to the firmware images and configs of the same tree, and run over ssh.

- [x] cross-build of the host binaries (kiseki-printer, kiseki-cli, kiseki-device, kiseki-monitor, kiseki-fwbuild) for aarch64 glibc 2.36 via zigbuild
- [x] deploy script: host binaries + Trident firmware images (main, tool) + configs + web assets to bigfoot:~/kiseki/<change>/, current symlink
- [x] cargo runner for the aarch64 target: rsync the binary and run it on the Pi over ssh
- [x] nextest archive recipe for running chosen tests on the Pi
- [x] docs (developer and user guide) and the check in docs/development.md
- [x] hwtest bean for the first run on the CM5 (hwtest 267, ksk-sb2l)

## Notes (implementation, for review)

- Built: scripts/deploy.sh (HOST [PRINTER.kdl], --no-build/--no-fw/--no-web/--keep N/--dry-run), scripts/remote-run.sh (cargo runner, KISEKI_REMOTE_HOST), scripts/zig-cc-aarch64.sh (linker for plain cargo / nextest archive); .cargo/config.toml target section for aarch64-unknown-linux-gnu.
- Verified: zigbuild release binaries need GLIBC_2.35 at most, NEEDED libc/libm only; two real deploys to the CM5 (first 22 MB, second only the DEPLOY file sent, old deploy pruned with --keep 1); every binary's --help on the CM5; cargo-zigbuild run through the runner (quoting, relative config path); cargo test through the runner (test binary --help); nextest archive builds (2.2 GB with debug info, 236 MB without).
- Not run: any test on the CM5 through nextest (needs the cargo-nextest binary there; not installed); nothing talked to a board.
- `cargo zigbuild run` does not exist; the run subcommand is `cargo-zigbuild run`.

## Fix round (review of 5d676f3f)

- 1 rsync's own exit status decides; stats go to a file. Tested with an rsync wrapper exiting 23: deploy fails, `current` unchanged, staging removed.
- 2, 4 Every deploy goes to a fresh `~/kiseki/.stage-*` (link-dest to current), finished on the host, `COMPLETE` written last, renamed (`<id>.2`, `.3`, ... when the name exists) and switched atomically. Pruning counts only directories with `COMPLETE`; an old-format directory without it is left alone with a note; stale staging dirs (over an hour) are removed. Tested: same-id redeploy (old dir untouched), rsync killed mid-copy, stale stage plus legacy dir with `--keep 2` (the last good deploy kept).
- 3 Host-written files under current/configs that the tree lacks are carried over and listed; host edits (changed since the last deploy per its `CONFIGS.sha256`, different from the tree) refuse the deploy unless `--overwrite-host-edits` (backup `<file>.host-edit-<old id>`). configs/ is a private copy per deploy (no hard links). Tested: carry, refusal, overwrite, next deploy.
- 5 remote-run: `ssh -t` when stdin is a terminal; otherwise a remote wrapper (program stdin /dev/null) kills the program when the connection's stdin closes, and the local side holds that stdin open through a FIFO until ssh ends. Tested with a stand-in ssh: SIGINT to the runner kills the remote program; real sshd: no hang on normal exit.
- 6 Config path made absolute before the cd; one outside configs/ is refused.
- 7 Devices from the config loader: `cargo build-fw CONFIG --device / --print` names them in its error (kiseki-fwbuild untouched).
- 8 `-c --no-times`: same-content files hard-link whatever their time stamp (tested: touched binaries share inodes).
- 9 The runner copies without times, so mtime is the last run.
- 10 `--dry-run` implies `--no-build`, creates nothing on the host (no mkdir, rsync dry-run into a stage name).
- 11 `--no-build` writes a "programs prebuilt, not checked" line into DEPLOY.
- 12 `.opencode/agents/bench.md` item 1 reverted to main; `bigfoot` kept (coordinator).
- 13 remote-run says when there is no `~/kiseki/current`; mixing trees documented in development.md.
- One real deploy to bigfoot (qktnymkx-*-dirty, 4 files sent); the builder's old deploy `lpqpvxpm-350a1e21` has no COMPLETE and stays until removed by hand.

## Summary of Changes

- Host binaries cross-built here for the Trident CM5 (aarch64, glibc 2.36) with cargo-zigbuild; `.cargo/config.toml` target section and `scripts/zig-cc-aarch64.sh` linker for plain cargo and nextest archives.
- `scripts/deploy.sh`: host binaries, Trident firmware images, configs and web assets deployed to `HOST:~/kiseki/<id>/` through a staging directory, `COMPLETE` marker and atomic `current` switch; pruning by `--keep`, host config edits carried over or refused, `--dry-run` touches nothing.
- `scripts/remote-run.sh`: cargo runner that copies a binary to the host and runs it over ssh, killing the remote program when the local side goes away.
- Nextest archive recipe and the dev loop in `docs/development.md`, user guide getting-started section, decisions entry, status line, hardware test queue notes.
- Only the first full run on the CM5 remains: hwtest 267 (ksk-sb2l).
