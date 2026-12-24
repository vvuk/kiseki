# 2b. Slicer configuration

This page sets up a printer in OrcaSlicer for Kiseki. You choose
OrcaSlicer's generic Klipper printer, enter the size of your bed, and make
the start and end G-code call macros that your Kiseki config has. It
assumes that Kiseki runs your printer
([Setting up your printer](02-setting-up-your-printer.md)).

## Create the printer

1. In OrcaSlicer, open the printer list and choose **Select/Remove
   printers (system presets)**. Under the custom printers, tick **Generic
   Klipper Printer** with your nozzle size, and confirm.
2. Select the new printer and open its settings with the edit button beside
   it. Turn on **Advanced** if a setting named below is missing.
3. On the **Basic information** tab, set **Printable area** and **Printable
   height** to those of your printer. Kiseki stops a print that moves
   outside the axis limits of its config. Check that **G-code flavor** is
   **Klipper**.
4. On the **Machine G-code** tab, change the start and end G-code as the
   next section says.
5. Save the preset under a name of your own.

If you already have an OrcaSlicer preset for this printer from Klipper, keep
it and start at step 3.

## Start and end G-code

OrcaSlicer's generic printer calls `PRINT_START` and `PRINT_END`. Kiseki's
standard macros are named `START_PRINT` and `END_PRINT`. A print stops at a
command Kiseki does not know, so the names must match.

### With Kiseki's standard macros

The macros are in `configs/macros/printing.kdl`. Add this line to your
printer's config, below `format-version 1` and beside any other `include`
lines:

```kdl
include "macros/printing.kdl"
```

Skip this step if your config includes `macros/all.kdl`, which contains the
same file, or the shipped Sovol Zero config, which has its own `START_PRINT`
and `END_PRINT`.

[Check and reload the config](06-running-kiseki.md#reloading-the-config).
Then replace everything in **Machine start G-code** with the line below. The
`M190` and `M109` lines there must go too: they heat the nozzle fully before
homing, and it oozes while the printer homes.

```text
START_PRINT EXTRUDER=[nozzle_temperature_initial_layer] BED=[bed_temperature_initial_layer_single]
```

Replace everything in **Machine end G-code** with this one:

```text
END_PRINT
```

`START_PRINT` heats the bed, homes with the nozzle at no more than 150 °C,
homes Z again on the hot bed, and heats the nozzle last. `END_PRINT` turns
the heaters off, lifts the nozzle and parks it.

`START_PRINT` does not measure the bed or purge the nozzle. If your config
has a `bed-mesh`, copy the macro into your printer's config, where it
replaces the included one, and add this line between `G28 Z` and `M109`. It
measures [only where the print goes](11-calibration.md#probing-only-where-the-print-goes),
before the nozzle is hot enough to ooze:

```text
BED_MESH_CALIBRATE ADAPTIVE=1
```

> **Note:** The standard `START_PRINT` accepts at most 250 °C for the nozzle
> and 100 °C for the bed, and stops the print above that. For hotter
> materials, copy the macro into your printer's config and raise the `max`
> of its parameters, within what your heaters allow.

### With your own macros

Keep your own names in the slicer, and check three things:

* Every macro that the start and end G-code call is defined in your Kiseki
  config. Klipper macros must be
  [rewritten](02a-migrating-from-klipper.md#rewriting-a-macro), because
  Kiseki's macro language is different.
* The parameters have the same names on both sides. A parameter the macro
  does not declare stops the print.
* The other boxes on the **Machine G-code** tab, and the start and end G-code
  of your filaments, call nothing that Kiseki lacks. Presets made for a
  particular printer often do, for example `TIMELAPSE_TAKE_FRAME`. Remove
  such a line, or define a macro with that name.

## Other settings

| setting | what to do |
|---|---|
| **Exclude objects** (process, **Others** tab) | Turn on, to be able to [cancel one object](14b-supported-gcode.md#object-labels-and-excluding-an-object) of a print. |
| **Use firmware retraction** (printer) | Leave off, unless your config has a [`retraction` block](03f-motion.md#firmware-retraction). |
| **Arc fitting** (process) | On or off. Arcs make the file smaller and the print no smoother. |
| **Activate temperature control** for the chamber (filament) | Leave off. It writes `M191` and `M141`, which Kiseki does not have. |
| A pause added in the preview | Do not use one. It writes `PAUSE`, and a print file cannot pause itself: the print stops there. |

## Send a print

Export the G-code file, drop it on the **Files** panel of the
[web interface](07-web-interface.md) and press **Print**.

To upload from OrcaSlicer itself, open its connection settings for the
printer, choose the host type **Octo/Klipper** and enter the address of
Kiseki's web interface with its port, such as `http://192.168.1.50:8780`.
Leave the API key empty: Kiseki does not look at it. **Test** checks the
connection. OrcaSlicer can then upload a file, or upload it and start the
print.

PrusaSlicer and other slicers that can send to OctoPrint work the same way,
with the host type **OctoPrint**. Do not choose a folder for the upload:
Kiseki's print files have none.

If the printer is already printing, or stays busy with another command for
5 seconds, the file is uploaded and the slicer shows that the print did not
start. It does not start later by itself. A file with the name of the one being
printed is refused.

> **Warning:** An upload from a slicer needs no password. Anyone on your
> network can start a print this way
> ([Access in detail](06a-access-in-detail.md#what-needs-a-login)).

## If the print stops at the start

Kiseki names the line and the reason:

| message | what to do |
|---|---|
| ``unsupported command `PRINT_START` `` | The config has no macro of that name. Correct the call in the slicer, or define the macro. |
| `START_PRINT: EXTRUDER=260 is above its maximum 250` | Raise the parameter's `max` in your own copy of the macro. |
| `X 240 is outside the axis limits 0..235` | Correct **Printable area** in the slicer. |

After changing the slicer's settings, slice the file again.
