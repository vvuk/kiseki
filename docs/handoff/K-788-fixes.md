# K-788 fix round

Review: four minors plus the notes the brief named. All squashed into
`pslurmxv`; no web or `kiseki-api` change.

## Findings

1. **Request path unbounded.** `Firmware::request` takes its own atomic
   slot (apart from the upload's, so a request does not block an upload):
   `429 busy` for a second `GET` or `HEAD` while one runs. The `busy`
   answer is now `Failure::busy("upload" | "request")`, 429 on both
   firmware paths. Test `a_second_request_waits_its_turn` (GET, HEAD, the
   upload unaffected, slot free after).
2. **Shutdown waits for the child.** `Firmware::stop()` (called by
   `Server::stop`, which now holds the firmware `Arc`) sets a flag the
   child poll loop checks every 20 ms: kill, wait, answer `503
   unavailable`; no new child starts once set. Test
   `shutdown_does_not_wait_for_the_child` (30 s child under a 60 s limit;
   shutdown returns at once, nothing staged).
3. **Upload deadline.** `Firmware::upload_deadline(framing)`: from the
   declared `Content-Length` (as the G-code upload), chunked keeps the
   deadline for the 128 MiB maximum (about 22 min; documented). Unit test
   `the_upload_deadline_follows_the_declared_length`. No end-to-end drip
   test (it needs a minute-scale real wait; `server::tests` already covers
   the `Deadline` wrapper).
4. **CAN socket inherited.** `socketcan_io.rs`: `set_cloexec` (`nix`
   `fcntl`, no unsafe) right after `CanSocket::open`. `SOCK_CLOEXEC` at
   creation is not possible: `socketcan` 4.0.0 calls
   `socket2::Socket::new_raw` itself, and doing the `socket(2)`/`bind`
   ourselves needs unsafe in a `forbid(unsafe_code)` crate. The gap is
   between the two calls and is documented at the call. Unsafe register
   unchanged (nothing added). Test
   `set_cloexec_hides_the_descriptor_from_children` (a real child, `/proc`
   check, on a UDP socket with the flag cleared); the CAN socket itself
   needs vcan and is not run here (not tested on `vcan0`).

   Other descriptors checked (all close-on-exec already): lock files
   (`owner.rs` opens with `O_CLOEXEC`); serial ports (`serialport` 4.10.1
   `O_CLOEXEC`, `try_clone` uses `F_DUPFD_CLOEXEC`; `serial.rs` only
   changes `O_NONBLOCK` with `fcntl`); std sockets, files and Unix
   sockets (std sets it); `signal_hook` iterators (self-pipe through std
   `UnixStream`). No raw `libc::socket`/`open`, `socket2`, `from_raw_fd`,
   epoll or eventfd in the workspace outside that; `kiseki-flash`'s
   `fcntl` only sets `O_NONBLOCK`.

## Notes done

- 5 (HEAD): now under the request slot (not refused; stays accepted).
- 6: `+` refused in chunk sizes (`Chunked`) and in the firmware
  `Content-Length` (`firmware::parse_decimal`). The G-code upload's
  `Content-Length` parse (older code in `server.rs`) is not changed.
  Tests `chunked_bodies_decode`, `decimal_numbers_are_digits_only`,
  `a_signed_length_or_chunk_size_is_refused`.
- 7: busy is 429 on both firmware paths; the `ErrorCode::Busy` doc is
  unchanged (other paths keep 409, moonraker 503): not touched.
- 8: a `try_wait` error now kills and waits the child.
- 10: the `fsync` is dropped (documented in the proposal).
- 13: the doc slip is fixed (`tests/remote.rs`).
- Not done: 9 (staging symlink), 11, 12, 14 (not asked for).

## Docs

`docs/remote-fw-build-proposal.md` section 15 (request slot, deadline,
digits, no fsync, shutdown kill, tests), `docs/user/05-flashing.md` (429).

## Checks

- `check-host.sh affected`: tests passed (2m 08s test-quick, 2m 14s
  total) but `cargo fmt --check` failed on one array; fixed with
  `cargo fmt`.
- `check-host.sh`: all passed (1m 43s test-quick, 1m 51s total).
- `check-fw-config.sh`: all passed (59 s).
- `check-web.sh`: not run (`kiseki-api` unchanged).
