---
# blt-pqc3
title: Idle release policy for enabled motors
status: completed
type: task
priority: normal
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
---

Since protocol 7 the device keeps drivers enabled until the host releases them; if the host dies they stay energised (at hold current after TPOWERDOWN). Decide: host idle timeout (Klipper-like motor-off after N s idle), and/or a device-side release on host loss (USB session end/DTR drop, link silence). Mind Z axes that drop when released. OPEN in docs/decisions.md.

## Options (2026-11-27, for the user to decide; still OPEN)

Hazard today: enabled drivers stay energised indefinitely; a new USB
session neither halts nor releases (changed from protocol <= 6, where a
driver was enabled only while a stream existed).

1. Host idle timeout only (motor-off after N s without motion, like other
   firmwares' idle timeout). Simple; does nothing if the host dies.
2. Device releases on host loss: USB disconnect / DTR drop, or no request
   for T seconds (link watchdog). Covers host crashes; drops unbraked Z
   axes on every disconnect and needs a keepalive while the host is idle.
3. Device halts (not releases) on host loss, host idle timeout releases.
   Stops motion when the host vanishes, keeps Z held; a dead host still
   leaves motors at hold current (TPOWERDOWN reduces to IHOLD).
4. Device drops to hold current only (it cannot: current is a register the
   host owns; would need device-side TMC writes).

Recommendation: 3 (device halts on USB session change and on link
silence > 1 s while a stream runs; host idle timeout releases, default
e.g. 10 min, per-axis opt-out for Z). Halting is always safe; releasing
is a printer-config decision, so it belongs to the host.


## Decision (user, 2026-11-26)

Motors are released on host loss after a timeout. The timeout is configurable and can be turned off entirely (motors then never release on host loss). Default: released.

Implementation notes (proposed, not yet confirmed): the device detects host loss itself (no valid message from the host for the timeout), halts motion, then releases drivers; the host sets the timeout per device from the printer config at bring-up; the device boots with the default on.

## Todo

- [x] Device-side watchdog in fw-core (expiry halts + releases, `HostLost` fault; link disconnect stops motion at once, releases at the timeout)
- [x] Wire: `kiseki/host/timeout` (protocol 9), bounds 1 s..24 h or off, boot default 5 s
- [x] Simulator hook (`SimHandle::host_disconnect`), STM32 firmware calls `host_link_lost` at every USB session change
- [x] Printer config `host-loss-timeout`, applied and verified at machine bring-up
- [x] Host liveness gaps fixed (driver setup, triggered-move wait, streamer long segments)
- [x] kiseki-cli `host-timeout [off|<s>]`, release note after `motor enable`
- [x] Docs (protocol, decisions, tmc2209, config, host-architecture, hardware-test-queue 40-42)
- [ ] Hardware check: test 40 (host killed, release timed)
- [ ] Hardware check: test 41 (USB unplugged mid-move)
- [ ] Hardware check: test 42 (setting off / values / reset default)
- [ ] User confirmation of the PROPOSED details (5 s default, 1 s minimum, 24 h maximum, disconnect = stop now / release at timeout, `Shutdown` severity of the expiry fault, 250 ms host alive interval)

## Summary of Changes (2026-11-27, sim only)

- kiseki-proto (protocol 9, schema hash 0x8c3d3c7ab6a09f90): `kiseki/host/timeout` request `Option<HostTimeout>` (None = query) -> `Result<HostTimeout, HostTimeoutError>`; `HostTimeout::{Off, Millis}`; `HOST_TIMEOUT_{DEFAULT,MIN,MAX}_MS` = 5000 / 1000 / 86 400 000; `FaultCode::HostLost`. Set 9 B, query 4 B, reply 9 / 5 B; 1-byte keys collision-free.
- kiseki-fw-core: watchdog in `poll` with a 64-bit silence counter (wrap-safe for any timeout as long as poll runs every < 2^31 ticks); any message with a known key restarts it; expiry halts and releases all, latching `HostLost` `Shutdown` (detail = ms) if anything moved or was enabled; `Device::host_link_lost` stops motion at once (`HostLost` `StopMotion`, detail 0), drivers stay until the timeout counted from the last host message; configured flags untouched. Tests: `tests_host.rs` (11).
- kiseki-sim: `SimHandle::host_disconnect`.
- fw/kiseki-fw-stm32: `new_session` (USB configured, disconnect, DTR change) calls `host_link_lost`; the timer runs in the SysTick motion interrupt. Size: text 64960, data 6192, bss 10560 (was 62852 / 6168 / 10536).
- kiseki-host: `Client::host_timeout`; `HOST_ALIVE_INTERVAL` 250 ms fire-and-forget clock requests in the streamer and in the triggered-move wait (to every device). Tests: `tests/host_loss.rs` (7).
- kiseki-config: device child `host-loss-timeout <seconds>|"off"`, default 5 s, bounds checked; summary shows it.
- kiseki-machine: bring-up sets and verifies it per device; a service pass between driver setups. Test `tests/host_loss.rs` (idle, dwell, long homing with an uninvolved device, 1 s timeout).
- kiseki-cli: `host-timeout [off|<seconds>]`; `motor enable` prints when the device will release.
- Follow-up: per-motor hold, blt-vpu7.



## Summary of Changes (stale-beans audit 2026-11-30)

Idle/host-loss release policy is built and tested in the simulator; the behaviour is recorded DECIDED in docs/decisions.md (2026-11-27). Hardware checks owed: #40 (host killed), #41 (USB unplugged mid-move), #42 (setting off / values). The numeric details (5 s default, 1 s minimum, 24 h maximum, 250 ms alive interval) stay as listed in decisions.md for the user to adjust.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 040 (ksk-1n0n, todo)
- hwtest 041 (ksk-k6nz, todo)
- hwtest 042 (ksk-tc2u, todo)
