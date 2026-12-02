---
# ksk-t6im
title: Machine streamer takes free slots from a Credit that can be older than recent acks
status: todo
type: task
priority: low
created_at: 2026-12-02T21:09:55Z
updated_at: 2026-12-02T21:09:55Z
---

Found in the review of ksk-qiip (2026-12-02). crates/kiseki-machine/src/machine.rs (around line 4445) sets st.free straight from a Credit's free; a Credit can be older than the host's later enqueues, so the count can overstate the room. Effect today is harmless: the device refuses the segment (QueueFull), the streamer sets st.free = 0 (around line 4328) and waits for the next Credit or its 50 ms position check; nothing faults, no segment is lost. kiseki-host motion.rs counts the monotonic completed field instead and is not affected. Make the machine streamer count completed the same way, with a test that orders a Credit before later acks.
