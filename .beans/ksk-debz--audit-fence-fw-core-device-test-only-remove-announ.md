---
# ksk-debz
title: 'Audit: fence fw-core Device test-only, remove announced, move host-loss/thermal timing tests to ctx'
status: completed
type: task
created_at: 2026-12-05T20:32:14Z
updated_at: 2026-12-05T20:32:14Z
---

Fix round for audit finding 14 (B-fwcore-device.md, base main 1b8eb6688f45).

- Fence the step-2 test-only surface behind cfg(test): Device, Shared::motion/house/link, schedule.rs; delete the now-unused schedule feature.
- Remove the announced flag in Shared/bump_news (written by the split contexts, read by nothing there; the test-only Device wrapper now always settles).
- Delete SimDevice and the sim's Device import; fix the stale usb_link.rs comment.
- Cover the order-sensitive host-loss and thermal (fault -> heaters off, deadline) cases of tests_host.rs / tests_thermal.rs on the MotionCtx/LinkCtx harness (added there; the Device tests stay).
- No device behaviour change.

## Summary of Changes

- `Device`, `schedule.rs`, `Shared::motion`/`house`/`link`, `Shared::words`/`topic_seq`/`faults_pending`/`house_msgs_pending`, the cores' `has_news`, `MotionCore::fault`, `HouseCore::host_timeout`/`thermal_refused`: `#[cfg(test)]`. The `schedule` feature of fw-core is gone (nothing outside fw-core's tests used it).
- `Shared::announced` removed (every `bump_news` set it; only the step-2 wrapper read it): the writer tokens `MW`/`HW`/`LW` carry a `PhantomData` lifetime; only the matching port constructs one, as before. The test-only wrapper now settles on every entry point. The shipped split contexts are unchanged (`MotionCtx` already passed `unsettled = true`).
- `kiseki-sim`: `SimDevice` and the `Device` import removed. `usb_link.rs` comment now names `LinkCtx`/`MotionCtx`. Doc links to `Device::*` in non-test code refreshed.
- New `tests_ctx_host_loss.rs`, six tests on `ctx::split` stepped in firmware order (one thread, `MotionCtx::tick` + `LinkCtx::pump`, `ready()` before each request): host-loss expiry halts, releases (driver pins checked through the mock HAL) and faults once; host-loss expiry with a stream running and a stop group joined stops the stream and clears the group (H's `STOP_HALT`, not masked by the fault's stop); host-loss expiry turns the heater off; link loss stops motion at once and releases at the timeout; heater deadline expiry turns the heater off with a `HeaterDeadline` warning; a thermal fault (shorted sensor) turns the heater off, stops motion and reaches the host through L. A mutation (H's release and heater-off removed) fails four of them; release without the pin write fails three; H's expiry without its halt request fails the running-motion test.
- Left on `Device`: the functional suites (`tests.rs`, `tests_thermal.rs`, `tests_groups.rs`, `tests_driver.rs`, `tests_eddy_probe.rs`, `tests_host.rs` timer-rule cases, `tests_schedule.rs` core-level cases): their results do not depend on core interleaving. The thermal timing rows already had core-level tests without the wrapper's settle (`ctx_motion_fault_turns_heater_pins_off_before_h_runs`, `ctx_link_lost_forces_heater_pins_off_in_l`, `ctx_h_write_then_check_undoes_an_on_write_after_a_pending_off`, `ctx_h_stop_word_reaches_m_next_tick`).
- Docs: `docs/firmware-contexts-proposal.md` (as built), `docs/dev/02`, `05`, `10` no longer say the simulator runs `Device`.
- No device behaviour change; no bug found.
