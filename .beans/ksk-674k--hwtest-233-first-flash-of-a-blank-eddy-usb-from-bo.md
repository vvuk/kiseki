---
# ksk-674k
title: "hwtest 233: First flash of a blank Eddy USB from BOOTSEL through the tool (ksk-gfgx) (needs the user)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 233 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 233" or "#233" mean this bean).

Implementation: ksk-gfgx

Note (ksk-m73k): a plain `cargo build-fw btt-eddy-usb --board` image now
carries the board file's probe at 400 kHz with the internal pull-ups off
(before: 100 kHz / internal, the RP2040 default). Its build hash equals the
no-option image's (ksk-ekpa), so the come-back hash check of 233 to 235
does not show which of the two runs.

- **Energised:** nothing: the Eddy USB has no motors or heaters; only its
  USB cable to the host.
- [ ] **Closes:** on hardware, flash slice 3's first flash from BOOTSEL
  (simulator and fakes only so far): PICOBOOT on a real RP2040 (commands,
  zero-length acknowledgements, status reply), the boot device found by
  its USB port path, the udev rule, erase/write/read timing, REBOOT
  starting the image, the come-back check.
- **Do** (the user plugs the board; before step 3 the udev rule
  `docs/user/examples/60-kiseki-rp2040.rules` is NOT yet installed):

  ```sh
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --print   # 1: the plan, touches nothing
  # 2: hold BOOT while plugging the Eddy USB in
  grep -l 2e8a /sys/bus/usb/devices/*/idVendor                          # its port path, e.g. 1-1.3
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash           # 3: expect refused: not named
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path <port>   # 4: no rule: answer y to the identity question; expect the rule printed
  # 5: install the rule (sudo cp ..., udevadm reload + trigger), replug with BOOT held
  sudo dmesg -C; (dmesg -w > /tmp/eddy-dmesg.txt &)                     # 6a: kernel log of the whole run (stop it afterwards: kill %1)
  time cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path <port>   # 6: answer y to the identity question
  ```

  The identity question is the shared "identity not checked" rule (user
  decision 2026-12-02): a board named by `--usb-path` cannot be asked who
  it is. Without `--yes` a terminal asks; with `--usb-path` and `--yes` it
  writes without a question, terminal or not (the notice still says
  IDENTITY NOT CHECKED); in 6 try once with the output piped and without
  `--yes` (`... --usb-path <port> < /dev/null | cat`, no terminal): refused
  before anything is touched.

- **Expected:** 1 prints `method        rp2040-rom` and the plan; 3: `no
  Kiseki USB device with id eddy`, exit 2, nothing opened; 4: `cannot be
  opened by this user` with the rule, exit 3, nothing written; 6: `USB
  <port> is an RP2040 in its ROM bootloader ... written because
  --usb-path names it`, the write and read-back of about 410 pages in 26
  sectors, `rebooting into the application`, then `flashed ... came back
  as eddy`, exit 0. Record the time of step 6 (estimate: under 5 s for the
  write). Then #210's checks. 4 and 6 first print `IDENTITY NOT CHECKED:
  only the USB id 2e8a:0003 and the port path <port> was verified ... will be
  ERASED` and ask.
- **Facts taken from documents this confirms:** the boot device's ids
  `2e8a:0003` (datasheet table 173); the PICOBOOT interface found by class
  0xff/0/0 and two bulk endpoints (tables 174, 2.8.5.3); the command layout
  and the empty acknowledgement in the opposite direction (table 175 and
  the text after it); EXCLUSIVE_ACCESS, EXIT_XIP, FLASH_ERASE, WRITE, READ,
  REBOOT with `pc` 0 (tables 176-181); that nusb can claim the PICOBOOT
  interface while the kernel's mass-storage driver holds the other one.

- **Record (observations the code's choices rest on):**
  - **`dmesg` and EXCLUSIVE mode 1** (the review's request; the code asks
    for mode 1, mass-storage writes refused, the drive stays mounted): in
    the log of step 6 note whether the kernel reports write-protect or I/O
    errors on the `sd` device, a surprise removal, or nothing; whether the
    `RPI-RP2` drive, if it was mounted, stayed mounted during the write; and
    what the log shows at the REBOOT (the device disconnecting). Expected:
    at most write-protect errors on the drive's own writes (none are made),
    no removal until the reboot.
  - **`GET_COMMAND_STATUS` as built:** the code sends `0xC1 0x42`,
    `wValue` 0, `wIndex` the interface, `wLength` **16** and reads a 16-byte
    reply (table 187). Table 186 (datasheet p. 150) prints `wLength` 0000h
    for the same request, but a control read with `wLength` 0 has no data
    stage and cannot return the 16 bytes table 187 describes; the code
    reads 16 and treats table 186's 0 as a misprint (re-read for the fix
    round: the doubt is about the table, not the code). The tool never
    provokes a refusal, so a normal run does not exercise it. Confirm it
    from a capture: `sudo modprobe usbmon`, then `sudo cat
    /sys/kernel/debug/usb/usbmon/<bus>u > /tmp/eddy-usbmon.txt` during 6;
    the control transfers in it (INTERFACE_RESET `41 41`, and GET_COMMAND_STATUS
    `c1 42` only if the ROM ever stalls) show the request as sent. If a run
    ever fails with `status unreadable` in a refusal message, this is the
    suspect: report the capture. Until then the request is UNCONFIRMED.

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** run by the agent without a terminal, so `--yes` stood in for the answer; the board was already in BOOTSEL with its drive mounted at `/media/sda1`. 1: plan with `method        rp2040-rom`, exit 0. 3: `no Kiseki USB device with id eddy (found: jv4d97r6md1r)`, exit 2. No terminal and no `--yes`: `the identity is not checked and there is no terminal to ask`, exit 2, nothing touched. 4 (no rule, `--usb-path 7-1.2 --yes`): the IDENTITY NOT CHECKED notice, then `cannot be opened by this user` with the rule, exit 3, nothing written. 5: the rule file installed as shipped; `udevadm trigger` gave the access without a replug (the `uaccess` ACL for the user, who has a seat session; the agent's own session is remote). 6: `writing 408 pages (26 sectors ...)`, `written and every page read back equal; rebooting into the application`, `flashed ... came back as eddy`, exit 0; 1.6 s for the whole command with the image already built. PASSED. `dmesg` of step 6: nothing during the write (no write-protect or I/O error, no removal); at the REBOOT `USB disconnect`, `FAT-fs (sda1): unable to read boot sector to mark fs as dirty`, then the new device 1209:0001 `Kiseki device` serial `eddy`, `ttyACM1`; the mount was gone afterwards. usbmon of step 6 (bus 7): only bulk transfers on the PICOBOOT endpoints (OUT 3, IN 4; the empty acknowledgements in the opposite direction as the code expects), no control transfer: neither INTERFACE_RESET nor GET_COMMAND_STATUS was sent, so the `wLength` 16 request stays UNCONFIRMED. Not done: the interactive question at a terminal.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
