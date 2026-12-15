# K-789 fix round

Findings of `K-789-review.md` (six minor, four notes). Rebased onto `main`
(`docs/dev/12-status.md` conflict resolved keeping both rows: the motor
groups row and the firmware row with slice 2b).

1. **Overall deadline and name lookup** (`daemon.rs`): the answer has one
   deadline, 120 s from the end of the request (`Within`, a reader that
   sets the socket timeout to what is left before every read); each read
   is still bound by 90 s. A body write keeps its per-write 90 s. The name
   lookup runs on a thread and is waited for 10 s (`resolve`; std has no
   lookup timeout, so a stuck `getaddrinfo` thread is left to finish).
   Test `a_dripping_peer_is_given_up_on_at_the_deadline`: a peer sending a
   byte every 100 ms, in the head and in the body, against a 1 s deadline.
2. **Connect advice**: now `ks-printer serve --listen 0.0.0.0:8780` (a
   non-loopback address needs a token) plus the `ssh -L` alternative. The
   other commands named in the messages are real: `ks-printer token
   add|list` (global `--config` may follow the subcommand), `--token-file`,
   `ks-fw flash --config`. Test `a_connection_failure_names_the_real_flag`.
3. **Host and Content-Length**: a host is `[A-Za-z0-9._-]+` or a bracketed
   `Ipv6Addr`; CR/LF, tab, space, non-ASCII refused. IPv6 zone ids
   (`%eth0`, `%25eth0`) are refused with their own message (choice: they
   do not belong in a `Host` header and the name lookup fails on them).
   Content-Length: digits only, a malformed, overflowing or differing
   repeated value is refused ("malformed or repeated Content-Length"); an
   identical repeat is allowed. Tests: `printer_urls` (extended),
   `interim_heads_are_skipped_and_lengths_must_be_clean`.
4. **422 with every image stored**: `result_of` keeps `total = stored +
   refused` and puts the import failure in `Uploaded::failure` ("stored N
   image(s) but ended with exit 1: <last stderr line>", or "was stopped"
   for no exit code); `main.rs` prints the image lines, then fails with
   it (exit 1, no next-step line). Test `an_upload_result_lists_every_image`
   extended.
5. **Missing tests**: token in no output and not in the `--out` copy
   (`build_printer_fetches_builds_and_uploads`, including the wrong-token
   run); `build_printer_uploads_nothing_when_a_device_fails` (second
   device's cargo fails, the responder saw the GET only, no `--out` file,
   "nothing was uploaded"); `an_early_refusal_is_read_while_the_upload_is_written`
   (32 MiB upload against a 401 peer that closes).
6. **Notes**: 1xx heads are skipped (at most 8, `100` and the like; 101 is
   not interim) with a test; the source-id refusal now ends "nothing was
   uploaded" (or the `build <zip>` equivalent), asserted in the new
   test; the rebase is done (note 10). Notes 8 needs nothing.

Docs touched: `fw/README.md`, `docs/remote-fw-build-proposal.md` (the
exchange paragraph).

No behaviour choice beyond: zone ids refused; an identical repeated
Content-Length allowed.
