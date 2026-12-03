---
# ksk-fzve
title: "hwtest 235: Eddy USB by `--uf2-dir` (the fallback) (ksk-gfgx) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 235 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 235" or "#235" mean this bean).

Implementation: ksk-gfgx

- **Energised:** nothing.
- [ ] **Closes:** on hardware, the `--uf2-dir` fallback: `INFO_UF2.TXT`'s
  `Board-ID: RPI-RP2` line (not in the datasheet: recorded from memory of
  the drive, to be confirmed), the mount's block device leading to the USB
  port path in sysfs, the UF2 write and reboot.
- **Do:** BOOT held at plug-in; mount the drive by hand (`udisksctl mount -b
  /dev/sdX1` or `sudo mount`); then

  ```sh
  cat -A <mount>/INFO_UF2.TXT                                # the file as it is, line endings shown
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --uf2-dir <mount>   # answer y to the identity question
  echo "exit code: $?"; dmesg | tail -30                    # the tool's exit code and the kernel log
  ```

- **Expected:** `INFO_UF2.TXT` has a `Board-ID:` line with `RPI-RP2`; the
  code's expectation of the file is from memory (the datasheet only says the
  file holds "a string description of the UF2 bootloader and version", p.
  142), so the check is tolerant of the case, spacing, line endings and any
  other lines (a version, a model) and strict only about that id. Paste the
  file's whole contents into the report whatever happens (if the line is
  absent the tool refuses with `not an RP2040 boot drive`);
  the tool names the drive's USB port (or says UNVERIFIED and asks), writes
  `kiseki.uf2`, and the board comes back as `eddy` with the build hash,
  exit 0.
- **Record:** the tool's exit code and the kernel log of the write. Once the
  last block is in, the ROM reboots and the drive disappears, so a sync or
  close error right at the end is expected and must NOT make the tool report
  a failed write (it says "every byte of the UF2 file was handed over, then:
  ..." and the come-back check decides); exit 0 when the board comes back as
  `eddy`. Note whether that message appeared. The drive's port is known,
  but the identity is not checked: without `--yes` the question is asked,
  with `--uf2-dir` and `--yes` it is not (the notice still says so).
