---
# ksk-nku4
title: 'flash slice 1: kiseki-flash skeleton, finding, ownership lock, state check, --print plan, probe-rs method, post-flash build-hash check'
status: completed
type: task
priority: normal
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-qec4
---

docs/firmware-flash-proposal.md section 8. Design accepted by the user 2026-12-01.


## Summary of Changes

- New crate `crates/kiseki-flash` (library, no CLI): `plan(Target, Request)` (method from bootloader + link per proposal section 3, `--flash-method` override, every non-probe-rs method an error naming its slice; finding by id, previous-id, `--port`/config path; `FlashPlan::describe` for `--print`), `flash(&FlashPlan, &mut dyn Env)`: identity locks (`Claim::UsbId` of id and previous-id) for the whole run, find, Identify (any schema), state reads on a matching schema (Describe, Position per motor, ThermalInfo + next ThermalReport), refusals (owned, not found, wrong id, moving always, heater on always for probe-rs, enabled driver without `--force-release`, unknown state non-interactive without `--force-release`, 0 or several probes, not confirmed), `probe-rs list`, `download --verify`, `reset` in a cleaned environment with timeouts through `kiseki-time`, come-back under the new id (same USB path when known) and the build-hash check; exit kinds 1/2(/3).
- `SystemEnv`: by-id listing, sysfs USB path, `SerialLink` + `Client`, subprocesses, terminal prompts.
- `kiseki-fwbuild`: `--flash`, `--flash-method`, `--port`, `--probe`, `--force-release`, `--yes`, `--dead-board` (`--uuid`/`--usb-path`/`--flash-only` refused with their reason), `FlashFacts` in `Plan`, `--print` shows the flash plan, exit codes 1/2.
- Tests: 23 unit/flow tests in virtual time (fake Env), 9 pty end-to-end tests with a fake `probe-rs` on a test PATH and simulated boards (success, old hash, never back, old id, tool fails midway, two probes, energised with/without `--force-release`, owned by a daemon with zero bytes on the pty, silent board non-interactive), 2 fwbuild tests.
- Docs: proposal section 11 (as built, differences), decisions rows (PROPOSED/impl), user guide 02/03, fw/README, development.md, dev guide ch. 11, AGENTS.md (status, repo map, check line), hardware tests 229 and 230 (renumbered from 228, 229 at rebase).
- Deferred: `--probe-board`, Z-aware warning (new bean); slices 2-5 have their beans.

## Fix round (review REVIEW-flash1)

- Finding 1: the probe is bound to the board checked. `kiseki/describe` gains `uid_hash` (wire change, schema hash only); the tool reads the chip UID through the chosen probe (`probe-rs read`, `ChipFamily::uid_address`) and refuses a mismatch before any write; a notice names probe, chip and board checked; when the identity cannot be checked, a confirmation naming probe and chip is required (`--yes` only with `--probe`).
- Finding 2: pre-flash requests are reads only (`PRE_FLASH_REQUESTS`, compile-time check); `tests/dead_host.rs` (virtual time, every 2 s for 60 s) shows the drivers release at the host-loss timeout and the heater at its deadline; stale thermal reports dropped; refusal advice corrected.
- Finding 3: unknown state needs a terminal confirmation or `--accept-unknown-state` (new flag, PROPOSED); `--force-release`/`--yes` never cover it.
- Findings 4/5: full probe selector and `--non-interactive` on every call after `list`; timeout kills the process group.
- Hardware tests 229/230 rewritten (start with `--print`, identity check, dead-host release, Z support). TOCTOU window: identity lock shown to refuse another process (pty test).
- Residual bean: ksk-10qt (heater state after a host-loss timeout).
- Delta review fix round: Ctrl-C/SIGTERM/SIGHUP while probe-rs runs are handled (first signal during `download` held until the write ends, then stop before the reset; second signal or any other call: group SIGTERM, SIGKILL after 2 s, reaped, locks held until then; PROPOSED); real-process pty tests; RP2040 `uid_hash` docs corrected; proposal's `--force-release` text corrected to `--accept-unknown-state`; shared UID test vector (`kiseki_proto::identity::uid_vector`).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 229 (ksk-qz6z, todo)
- hwtest 230 (ksk-ssun, todo)
