---
# ksk-ffhm
title: 'Eddy calibration via daemon, slice 1: API, daemon, CLI client, tests'
status: completed
type: task
priority: normal
created_at: 2026-12-02T20:43:08Z
updated_at: 2026-12-02T21:28:18Z
parent: ksk-ih46
---

docs/eddy-calibration-daemon-proposal.md section 11 slice 1: machine additions (sweep callback, session read, X/Y refusal, F6 text), kiseki-api eddy.* + stale code + state eddy object, daemon rules (sections 4-6), kiseki-cli --daemon eddy, virtual-time tests (section 7), docs. After user decisions.

## Summary of Changes

Slice 1 built on the simulator (not on hardware): machine-layer sweep progress callback, in-memory session read, X/Y motion refused during a session, `disable`/`shutdown` close the session, text fixes (5 mm jog comment, `eddy-eddy-probe` prefix); `kiseki-api` `eddy.*` methods, `stale` code, `eddy` state object, fixture and web types; daemon stale-jog rule (intake and command thread, empty queue, 1 s pickup), cancel-on-release for disable/M84, reload, reconnect, estop and abort mid-sweep, held config updated after accept; `kiseki-cli --daemon eddy ...`; tests (daemon 11, machine 1, CLI 1); docs (proposal decisions and section 14, eddy-probe.md, user guide 09, AGENTS.md, hardware tests 239-242). Follow-ups: ksk-j09n (blind X/Y moves), ksk-8kvs (machine idle timeout), ksk-z7rn (web page).
