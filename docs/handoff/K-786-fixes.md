# K-786 fix round: branch `fw-request-zip` (change ttkmyyuu)

Review file: K-786-review.md (findings 1-10). Fixes squashed into
ttkmyyuu, bookmark `fw-request-zip` kept on it. Not landed, not rebased:
the base is still `oomxuoqu` (K-785). No commit is conflicted.

## Per finding

1. **major, central directory parsed before the limits: fixed.**
   `bundle::layout` reads the end record itself (the last 22 bytes; no
   comment or data after it). Entry count at most 128 and central-directory
   size at most count x (46 + 160 + 128) are checked before anything else is
   read. A zip64 end record is read for those two numbers and then refused.
   Next the central directory is walked, the kind is taken from the first
   name, and the file size and count are checked against that kind. `read(path)` runs
   this on the file with seeks and reads the file only up to its kind's
   limit (4 MiB for a request). The crate then parses the same bytes and
   must report the same records (count, names, offsets, sizes, CRCs).
   Test `a_hostile_end_record_is_refused_before_the_file_is_read`:
   - an in-memory zip64 end claiming 2,600,000 entries;
   - a plain end with 65534;
   - three entries in a 1 MiB central directory;
   - a sparse 127 MiB file whose zip64 end claims 2.6M records, refused
     with peak RSS growth under 8 MiB (asserted via VmHWM);
   - a sparse 5 MiB request zip, refused by the 4 MiB limit with growth
     under 2 MiB.

   The whole test runs in 0.6 s.
2. **minor, a stem named twice: fixed.** `Request::parse` refuses a
   `request` line whose stem or device was already requested. Test
   `a_request_names_each_image_and_device_once` (same stem, and same device).
3. **minor, control characters: fixed.** `manifest_text` refuses any
   character that is not `\n` and not `bundle::printable`, in both
   formats. `printable` excludes C0, DEL and C1, plus invisible format
   characters: bidi overrides and isolates, zero-width characters, BOM,
   soft hyphen, U+2028/2029, interlinear annotation. CRLF manifests are now
   refused. The device of a `request` line is not further restricted,
   because the config does not restrict device names. Choice for the
   user: printable rather than the config's name characters. The writer
   blanks such characters in skipped reasons and the config name to spaces
   (`bundle::one_line`, now used by `make_request` too).
   `Request::to_zip`/`Images::to_zip` read their zip back through the
   parsers. Test `a_manifest_holds_printable_text_only`.
4. **minor, imported key keeps the zip's `info imported`/`info origin`:
   fixed.** `check_image` drops those lines; import appends its own. Test:
   `import_checks_every_image` now gives the desktop key
   `info imported 2020-...` and `info origin trusted-desktop`, then asserts
   that the stored key has neither and that
   `built_with` = `built with rustc 1.95.0 (test), imported now, test`.
5. **minor, no-cargo refusal with --force-rebuild/--out: fixed.** New
   `forced_line`: "`flash` with --force-rebuild (or --out DIR) always
   builds (saved images are not used): leave it out to flash saved
   images", then the no-toolchain text. This covers both paths:
   - every-device: `--force-rebuild` and `--out`;
   - one device: `--force-rebuild`, which no longer falls through to
     cargo's spawn error.

   One-device `--out` still uses a hit, as before (pre-existing difference
   with every-device, left as is). Tests: `round_trip_on_one_machine_flashes_without_cargo`
   (every-device `--force-rebuild`, `--out outdir`, one-device
   `--force-rebuild`); `tests/elf.rs` `a_package_flashes_its_saved_image`
   now expects the refusal instead of "cannot run cargo".
6. **minor, second lookup can fall into cargo: fixed.** `flash_every`
   keeps the first pass's hits by stem. When every image is saved, stage 1
   and `--dry-run` use those paths and never look up again. A missing one
   (unreachable) is refused ("its saved image is gone: run flash again"),
   never built. **No regression test**: the race is inside one process
   and there is no hook to inject it. The all-hit path itself is covered by
   the round-trip test's no-cargo `--dry-run`.
7. **note, local/central disagreement, overlap, data around: fixed (cheap
   with the hand reader).** `layout` requires the following:
   - the first local header at 0;
   - each next one directly after the previous entry's data;
   - the last data ending at the central directory, and nothing after the
     end record;
   - local name, flags, method, CRC and both sizes equal to the central
     record;
   - no data descriptor.

   Test `local_headers_agree_and_nothing_surrounds_the_entries` covers all
   the reviewer's cases: local name `../../../etc/evil` and a same-length
   other name, local bzip2 and deflate, lying local size, shared local
   header, 1000 bytes or an ELF header before, 1000 bytes after.
8. **note, bare `$CARGO`: fixed.** `cargo_available` looks a name without
   a separator up in `PATH`. Test (in the round trip): `CARGO=kiseki-test-cargo`
   with `PATH` holding it asks cargo (its log has `metadata`) instead of
   refusing; a bare name not on PATH is refused.
9. **note, docs: fixed.** Proposal 5.2 now points to the as-built
   sections; new "Slice 1b fix round (K-786)" as-built section.
10. **note, test coverage:** findings 1-4 and 7 now have tests (above).
    The KDL-smuggled board-line test the reviewer suggested was not added
    (not in the brief).

## Choices for the user

- Manifests refuse any non-printable character (control or invisible
  format), not only controls; CRLF manifests are refused.
- `flash --out DIR` without `--device` and with no cargo says the flag
  always builds and to leave it out; one device with `--out` still uses a
  saved image (unchanged).
- The reader refuses any zip with a comment, data before/after, zip64,
  data descriptors, or extra fields over 128 bytes: only what `ks-fw`
  writes is taken.

## Check results

- `scripts/check-host.sh affected`: passed (it selects every test because
  `.config/nextest.toml` changed). test-quick 1m 57s, total 2m 09s.
  `kiseki-cli monitor_cmd` did not time out.
- `scripts/check-host.sh`: passed. test-quick 2m 37s, total 2m 42s.
- `scripts/check-fw-config.sh`: all passed, 32 s total.
- Slow test `a_custom_board_file_travels_and_builds_with_its_build_hash`
  (`--profile gate`): passed, 7.8 s.

## Commit

ttkmyyuu (description updated for the reader's layout check, manifests
and import info lines), bookmark `fw-request-zip`; base `oomxuoqu`
(K-785), not rebased onto current `main`; no conflicted commit.
