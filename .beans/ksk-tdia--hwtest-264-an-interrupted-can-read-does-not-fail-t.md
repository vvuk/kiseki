---
# ksk-tdia
title: 'hwtest 264: An interrupted CAN read does not fail the link'
status: todo
type: task
created_at: 2026-12-05T20:58:50Z
updated_at: 2026-12-05T20:58:50Z
parent: ksk-r7oy
---

Implementation: ksk-tpbz (audit finding 10: `socketcan_io.rs` treats `ErrorKind::Interrupted` like WouldBlock on send, receive and timed receive).

- [ ] **Closes:** ksk-tpbz, finding 10 on hardware.
- **Equipment:** the Trident: Octopus H723 on USB and the EBB36 on CAN
  through a USB-CAN adapter on the host (`can0`), as
  `trident-octopus-ebb36.kdl` expects. Bring-up needs both devices, so the
  EBB36 alone cannot run this config. hwtest 076 done first.
- **Setup:** `can0` up at the configured bitrate; Common setup.
- **Do:** a signal sent to the process (`kill -INT <pid>`) goes to any
  thread that does not block it, usually not the CAN reader, so it says
  nothing about this fix. Send it to the reader threads themselves
  (`tgkill`), and use a signal the one-shot modes ignore (SIGHUP: "signal:
  SIGHUP ignored (one-shot)", `kiseki-printer` `oneshot_signal`), so the run
  must go on undisturbed. SIGINT would not do: delivered to a reader
  thread it still runs the process's handler, which starts a clean stop,
  so a link failure from the EINTR could hide behind the stop. The host's
  reader threads are named `kiseki-rx<N>` (`relay.rs`, one per device link); signal all of them, so
  the CAN one is hit whatever its index. Its blocked wait (a `poll` or a
  read with a receive timeout) is never restarted after a handler, so each
  signal returns EINTR there (`signal(7)`, "Interruption of system calls
  and library functions by signal handlers").

  ```sh
  kiseki-printer --config configs/printers/trident-octopus-ebb36.kdl \
      exec 'G4 P90000' & PID=$!
  sleep 5                                    # past bring-up
  for i in $(seq 1 200); do
    kill -0 $PID 2>/dev/null || break        # the dwell ended early: a failure
    for t in /proc/$PID/task/*; do
      case "$(cat $t/comm 2>/dev/null)" in kiseki-rx*)
        python3 -c 'import ctypes,sys; ctypes.CDLL(None).tgkill(int(sys.argv[1]), int(sys.argv[2]), 1)' \
            $PID ${t##*/} ;;
      esac
    done
    sleep 0.1
  done
  wait $PID; echo "exit $?"
  ```

  (`1` is SIGHUP; `tgkill` is in glibc 2.30 and later.) The 90 s dwell
  outlasts the loop with margin (200 rounds of about 0.1 s sleep plus one
  `cat` per task and one `python3` per reader thread: about 40 s, plus the
  5 s settle). Note the time the loop ends; it must be before the run
  exits. Repeat 5 times.

  Optional smoke test of the daemon: run it on the same config, watch it
  with `kiseki-cli console`, and send SIGINT to its `kiseki-rx*` threads
  the same way once. That starts the daemon's clean stop at the same time
  as the EINTR, so it shows only that the stop is clean; the SIGHUP `exec`
  runs above are the test.
- **Expected:** in every `exec` run the signal loop finishes all 200
  rounds before the dwell ends; "signal: SIGHUP ignored (one-shot)" lines
  appear (at least about 200; deliveries close together merge into one
  line, so not 200 x the number of reader threads); the run completes the
  dwell and exits 0, with no `link failed`, socketcan I/O error or device
  fault in the output or the log; the next bring-up works at once. The
  daemon smoke test stops cleanly with no link failure logged. Before the
  fix an EINTR on the CAN reader failed the link (`relay.rs` `port.fail`)
  and the `exec` run ended in a link fault.
