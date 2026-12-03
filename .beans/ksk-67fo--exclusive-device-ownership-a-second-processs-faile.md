---
# ksk-67fo
title: 'Exclusive device ownership: a second process''s failed bring-up halts a board a running print owns'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T04:54:35Z
updated_at: 2026-12-02T12:00:00Z
---

Found in the delta review of ksk-qung (fix round 3eadd96e). Device ports are not opened exclusively: no TIOCEXCL or flock on the tty (crates/kiseki-link, kiseki-daemon), and CAN is a shared bus. A second process on the same board (another daemon, `kiseki-cli --config X machine` while the daemon prints) used to destroy a running print only if its own bring-up *succeeded* (configure releases the configured steppers). Since ksk-qung a bring-up that *fails* after pass 1 also halts every started device, clears pin schedules, switches heaters off and releases every motor the image has (`Started::make_safe`), and a failure is the likely outcome when two readers share a tty. Hazard: the print is killed, a belted Z drops onto the bed, the heaters go off mid print. This widens an existing ownership gap; it is not new in kind.

Safety-relevant: build with opus, review with opus.

Candidates (decide in a short design note first):
- advisory lock on the tty (TIOCEXCL, or flock on the device node) taken at open, held for the link's life; the second opener gets a clear "device in use by pid N" error before it sends anything.
- a lock file per device id in the daemon's data directory (covers CAN, where there is no per-device node); cooperative, so a debug CLI must take it too.
- a device-side session owner token: the host sends a random token with the first counted message; the device refuses halt/release/enable from another token until its timeout lapses. Needs a wire change (SCHEMA_HASH), so it is the heavy option.
- optionally narrow `make_safe` to the motors the config names plus any the device reports enabled (`GetPosition.enabled`), so a failed bring-up does less to a board it does not own.

Referenced from docs/daemon-proposal.md section 13 (safety row, residuals) and docs/protocol.md "Host-loss watchdog".


## Summary of Changes

- `kiseki_link::owner` (new): exclusive non-blocking `flock` on lock files in `$KISEKI_LOCK_DIR` (default `/run/lock/kiseki`, created 1777; unusable = refusal). Keys: serial node by device number (aliases contend), USB id, CAN interface, (CAN interface, id). In-process counted handles; `claim_all` sorted, all or nothing; owner text `pid N, program` for the error. Identity claims need no open port (for the future flash tool).
- `SerialLink::open` and `SocketCanIo::open` claim before opening (every open site covered: daemon, `kiseki-cli --config`, plain CLI, `bootloader`, `devices`).
- `kiseki_machine::device_claims`/`claim_devices`; `open_links_with` claims every device before touching any.
- Daemon `real_source` keeps the last successful claim for its life (retries, faults, reconnect, reload; a reload that drops a device releases it). A second daemon stays `no-device` with the owner in `last_error`.
- `make_safe` unchanged (reasoned in daemon-proposal section 13).
- Tests: 7 unit tests (contention, release on drop, child killed, symlink alias, all-or-nothing, identity locks, lock dir); `kiseki-daemon/tests/ownership.rs` with real binaries over ptys (no byte reaches an owned pty; reconnect keeps ownership; kill -9 hands over; plain CLI after SIGTERM).
- Docs: daemon-proposal section 13 "Device ownership", host-architecture, protocol, user guide pages 03/04/08/09, decisions (4 PROPOSED rows), hardware test 227, AGENTS.md.
- Not tested: SocketCAN locking (no vcan run), real USB tty.

## Fix round (review own67)

- Lock dir and files hardened (finding 1): directory `lstat`-checked on every claim (real directory, owner root or self, sticky if world-writable; created `1777` by root, `0755` by a user, then checked; `docs/user/examples/kiseki-tmpfiles.conf`); files opened `O_NOFOLLOW | O_NOCTTY | O_CLOEXEC`, regular with one link, owner text after the lock and an inode re-check (retry, then refuse). No `unsafe` (nix `user` feature for `geteuid`).
- A path open also claims the board's USB identity (finding 2): `owner::usb_ids_of_node` (sysfs + by-id, injectable `IdentityRoots`); `usb_id_of` and the USB name constants moved to `kiseki_link::owner` (the one mapping; re-exported by `kiseki_machine::devices`).
- Only hosts lock (finding 3): `SocketCanIo::open_device` for `kiseki-sim --can`.
- Tests use `owner::private_lock_dir_for_tests` (finding 4); a `--sim` daemon takes no lock (tested).
- `kiseki-cli --config` keeps its persistent locks for the session (finding 5); USB node locks go with the port (`Ownership::persistent`, finding 6) in the daemon and the CLI.
- Docs: daemon-proposal section 13 (threat model, identity, residuals, cloexec), host-architecture, user pages 04/08/09, decisions rows, hardware test 227 (unplug/replug, absent-then-plugged polling, reset during an interactive session), development.md.


Delta review fix round: re-plug race on open closed (`claim_and_open`: the opened descriptor's node and recomputed USB ids must match the claim, else closed unwritten and retried, then refused), sysfs walk stops at the first USB device (no serial: no identity), identity locks taken before node locks, lock directory sticky if group- or world-writable, debug-only test env for identity roots (`KISEKI_TEST_BY_ID_DIR`, `KISEKI_TEST_SYS_DIR`), CLI-session identity test, docs (bootloader has no identity; flash tool must hold the identity; pre-created lock files; only the last lock-dir component checked; shared serials).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 227 (ksk-0ynh, todo)
