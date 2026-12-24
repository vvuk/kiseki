# 2. Setting up your printer

This chapter is an overview of how a real printer gets from a fresh install
to its first print. Each step says what to do in the ordinary case and names
the chapter that has the rest. It assumes that you have installed Kiseki on
the printer's computer ([Getting started](01-getting-started.md)).

If the printer runs Klipper now, follow
[Migrating from Klipper](02a-migrating-from-klipper.md) instead. It goes
through the same steps with the differences that matter.

Read [Safety and limits](14a-safety-and-limits.md) before you connect a
motor or a heater. [Hardware status](14e-hardware-status.md) lists the
supported boards.

| step | what you do | more in |
|---|---|---|
| 1 | get what your boards need | [Flashing](05-flashing.md#before-the-first-flash) |
| 2 | describe the printer | [Printer configuration](03-printer-configuration.md) |
| 3 | build the firmware | [Building firmware](04-building-firmware.md) |
| 4 | flash the boards | [Flashing](05-flashing.md) |
| 5 | start Kiseki | [Running Kiseki](06-running-kiseki.md) |
| 6 | check the hardware | [below](#6-check-the-hardware) |
| 7 | calibrate | [Calibration](11-calibration.md) |
| 8 | print | [The web interface](07-web-interface.md) |

## 1. Get what your boards need

| board | needs |
|---|---|
| STM32, on USB, CAN or a UART | the Katapult bootloader, [installed once](05-flashing.md#installing-katapult) with `dfu-util`; or a debug probe |
| RP2040 | a [udev rule](05-flashing.md#access-to-the-boards) on the printer's computer |
| on CAN | a USB CAN adapter, or a [mainboard that is one](03j-can-adapter.md) |

Your user must be allowed to open serial devices. Add yourself to the group
`dialout` (`uucp` on some distributions), then log in again:

```sh
sudo usermod -aG dialout $USER
```

## 2. Describe the printer

The printer config is `~/.config/kiseki/printer.kdl`. If Kiseki ships a
config for your printer, include it and add what belongs to your machine
alone. For a Sovol Zero:

```kdl
format-version 1
include "printers/sovol-zero.kdl"
device "main" { link "usb" id="my-zero"; }
machine { password "my own password"; }
```

The `id` is the *device id*, a name you choose for the board. It is built
into the board's firmware, and the host finds the board by it.

You can edit the file with a text editor, or in the browser on the
[Setup page](07-web-interface.md#setup-the-config-editor), which can also
build a config from nothing. For the Setup page, start the daemon as in step
5; it runs without a printer until the config has one.

[Your own printer's file](03d-your-own-printers-file.md) lists the shipped
configs. Check the result:

```sh
ks-printer check
```

You can also run it on the simulator with `ks-printer serve --sim`.

## 3. Build the firmware

If you let the installer set up Rust, there is nothing to do: the next step
builds what it needs. On a small computer that can take more than ten
minutes.

If the printer's computer cannot build, a desktop with the same Kiseki
release can do it. Run one command on each:

```sh
ks-fw build --use-remote-builder                # on the printer
ks-fw remote-builder --printer <printer-host>   # on the desktop
```

[Building on another machine](04a-building-on-another-machine.md) describes
this and two other ways.

## 4. Flash the boards

The first flash of a board needs its bootloader started by hand:

1. Connect the board and put it in its bootloader: Katapult with a double
   press of reset, an RP2040 by holding BOOT while you plug it in.
2. Flash it, naming where it waits. For a board in Katapult on USB:

   ```sh
   ks-fw flash --device main --port /dev/serial/by-id/usb-katapult_<...>
   ```

[First flash from other firmware](05-flashing.md#first-flash-from-other-firmware)
has the command for each kind of board.

If a board is on CAN,
[set up the CAN interface](03j-can-adapter.md#setting-up-the-interface-so-that-it-survives-a-reset)
before you flash it. If the mainboard is the CAN adapter, flash the
mainboard first: the interface appears with its new firmware.

From then on, `ks-fw flash` alone updates your boards, and the Setup page's
**Firmware** tab does the same for one board at a time.

## 5. Start Kiseki

```sh
systemctl --user enable --now kiseki
sudo loginctl enable-linger $USER
```

The second command lets the service start at boot and keep running when you
log out. If you did not install the service, run the installer again.

Open `http://<printer>:8780/` in a browser on your network and log in. The
password is `kiseki` until your config sets one. The top bar shows the
printer's state: **idle** means that every board answered.
[Running Kiseki](06-running-kiseki.md) says what the other states mean, how
to read the service's log, and who may connect.

## 6. Check the hardware

Go through these in order, with a hand near the power switch. The panels are
on the [Dashboard](07-web-interface.md#the-dashboard).

1. **Temperatures.** Every sensor in the Temperatures panel shows room
   temperature.
2. **Endstops.** Open the **Advanced** view of the Toolhead panel. Hold one
   switch down and press **Read** beside **Endstops**: only that one must
   say `triggered`. Repeat for each switch.
3. **Motor directions.** Put the toolhead in the middle of its travel by
   hand. Type `M17` in the Console panel to turn the motors on, then
   `FORCE_MOVE X=5 SPEED=5`, and the same with `Y` and `Z`. The nozzle must
   move right, back, and away from the bed.
   [When a motor turns the wrong way](02a-migrating-from-klipper.md#when-a-motor-turns-the-wrong-way)
   says what to change.
4. **Homing.** Home X, then Y, with the buttons in the same **Advanced**
   view. The **EMERGENCY STOP** is at the top right.
5. **Heaters.** Set the hotend to 100 °C and the bed to 50 °C, one after the
   other, and compare with a thermometer.
6. **Z.** Check the probe as its page under [Sensors](13-sensors.md) says.
   An eddy probe must be
   [calibrated](13a-eddy-probe.md#calibrating-the-eddy-probe) first. Then
   home Z.
7. **Extruder.** Heat the hotend to printing temperature, mark the filament,
   extrude 100 mm in the Toolhead panel and measure. Correct the stepper's
   [`rotation-distance`](03f-motion.md#steppers) if it is off.

## 7. Calibrate

The **Calibrate** tab goes through heaters, probe, bed mesh and input shaper
step by step. [Calibration](11-calibration.md) says which ones your printer
needs, and in what order.

## 8. Print

Drop a G-code file on the **Files** panel and press **Print**. Before the
first one, check your slicer against
[Slicer settings](14b-supported-gcode.md#slicer-settings).
