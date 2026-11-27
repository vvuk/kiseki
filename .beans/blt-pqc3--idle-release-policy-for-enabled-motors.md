---
# blt-pqc3
title: Idle release policy for enabled motors
status: todo
type: task
priority: normal
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-27T03:24:52Z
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
