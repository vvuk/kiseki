# Config overlays

Status: stage 1 of section 10 is built and described in
[config.md](../config.md), "Overlays". The rest is not built. The layering
of config files, `depends-on` and the saved data as they are today are
described there under "Includes" and "Saved data".

Some settings depend on what is on the printer at the moment. Each build
plate needs its own eddy probe calibration. PETG wants its first layer
slightly higher than PLA. An *overlay* is a named set of settings in the
printer config that is loaded and unloaded while the printer runs. Loading
one merges it onto the config by the rules that merge an including file
onto the file it includes.

## 1. What is decided

* An overlay has a name and no type. "Plate" and "filament" are naming
  conventions of the user, and Kiseki attaches no meaning to them.
* Kiseki marks each setting that an overlay may change. A setting is not
  overridable unless marked.
* One command, `OVERLAY`, loads and unloads, both in one step if wanted.
* Overlays apply in the order they were loaded. A later one wins.
* The saved data is itself an overlay, named `saved-data`, always loaded
  and always first.
* A calibration saves to `saved-data` when no other overlay is loaded.
  When one is, the user must say where to save.
* An existing saved data file is converted without asking.
* `OVERLAY` is refused from the console while a print runs.

## 2. In the config

```kdl
overlay "plate-textured-pei" {
    alias "Textured PEI Plate"
    alias "Textured"
    eddy-probe "probe" { tap { adjust -0.01; }; }
}

overlay "plate-smooth" {
    alias "Smooth PEI Plate"
    eddy-probe "probe" { calibration; }
}

overlay "filament-PETG" {
    gcode-offset { z 0.03; }
}
```

An overlay holds `alias` lines and top-level nodes of the config, written
as an including file would write them: only the values that change.

* Names and aliases share one namespace and are compared without regard to
  case. The same one twice is an error when the config loads.
* A setting that is not overridable is an error when the config loads,
  with the overlay's file and line, whether or not the overlay is used.
* `remove` is refused inside an overlay, except in `saved-data`.
* Each overlay is checked on its own against the base config when the
  config loads, so a wrong value is found before a print needs it. A
  combination of overlays is checked when it is loaded.

A `calibration` without a block replaces the one below it, as any child
without a block does. It means "not calibrated": with `plate-smooth`
loaded, homing Z with the eddy probe is refused until that plate has a
calibration of its own. Without the line, the plate uses the calibration
below it. That is right for a plate that behaves like the usual one.

A plate and a filament that need a value of their own together get a third
overlay, `plate-textured-pei-PETG`, loaded after both.

## 3. The command

```
OVERLAY UNLOAD="plate-*" UNLOAD="filament-*" LOAD="{params.PLATE}"
OVERLAY LOAD="filament-{params.FILAMENT}" OPTIONAL=1
```

| parameter | meaning |
|---|---|
| `UNLOAD=` | A name, or a pattern in which `*` stands for any text. Patterns match names, not aliases. May be repeated. |
| `LOAD=` | A name or an alias, exactly. May be repeated; loaded in the order written. |
| `OPTIONAL=` | `0` (the default): a `LOAD` that names no overlay is an error. `1`: it is a warning. |

Without parameters, `OVERLAY` lists the loaded overlays in order, then the
others.

* All unloads come first, then the loads, wherever they stand in the line.
  Only the final result is compared with the settings in force. Unloading
  and loading the same plate in one command therefore changes nothing, and
  Z stays homed.
* When the command fails, nothing changes: the unloads are not done
  either.
* With `OPTIONAL=1` and an unknown name, the unloads are still done.
  Otherwise a filament without an overlay would print with the previous
  filament's values.
* An `UNLOAD` that matches nothing is not an error. The first print after
  an installation has nothing to unload.
* Loading an overlay that is loaded already moves it to the end.
* `saved-data` cannot be loaded or unloaded. `UNLOAD="*"` leaves it alone,
  and naming it is an error.

In a print the command waits until the moves before it have finished. It
is refused while a print is paused, and from the console or the API while
one runs.

## 4. What applies, and when

The config in force is always computed from the start: the config file with
its includes, then `saved-data`, then the other loaded overlays in order.
Unloading is the same computation without the overlay, so nothing has to be
undone and nothing can be left behind.

A config reload ends the session: heaters off, motors released. An overlay
cannot do that in the middle of a start macro. The settings marked
overridable are therefore those that the machine can change while it runs,
and each says what else its change makes invalid:

| setting | a change also |
|---|---|
| `eddy-probe` `calibration` | makes Z unhomed; drops the bed mesh and the correction made by a homing tap |
| `eddy-probe` `tap` `adjust` | makes Z unhomed if it was homed by tap; drops the bed mesh |
| the other settings of `eddy-probe` `tap` | nothing; used from the next tap |
| `gcode-offset` `z` (section 5) | nothing; used from the next move |
| an extruder's `pressure-advance` | replaces a value set by `SET_PRESSURE_ADVANCE` |
| an extruder's `retraction` | nothing; used from the next retraction |

Only a setting whose value differs is changed. A value set by a command
stays when the overlay does not touch that setting.

Pins, devices, buses, axis limits, motor currents, heater limits and
firmware options are not overridable. No overlay changes a firmware image,
and `ks-fw` ignores `overlay` nodes. The probe's `drive-current` is not
overridable at first either: it is written to the chip at bring-up, and
changing it later needs work of its own. Until then every plate is
calibrated with the same drive current.

## 5. A filament's Z offset

`tap` `adjust` corrects a measurement: how far the height the tap finds is
from the true contact. It belongs to the probe and the plate. How much a
filament's first layer is squeezed has nothing to do with the probe, and
applies as well with a switch probe or an endstop.

`gcode-offset` therefore gets a setting `z`, in mm, 0 by default. It is
added to every Z of the G-code, on top of the live offset of
`SET_GCODE_OFFSET`, which stays separate: `SET_GCODE_OFFSET Z=0` does not
clear the config's part. `GET_GCODE_OFFSET` and the front ends show both.

The plate's `adjust` and the filament's `z` add up because they are two
settings. Two overlays that both set `gcode-offset z` do not add up: the
later one wins, as for any setting.

## 6. Saved data

The file `<stem>.saved-data.kdl` holds overlays and nothing else at its top
level but `format-version`:

```kdl
format-version 1

overlay "saved-data" {
    heater "hotend" { control "model" { /* ... */ }; }
    eddy-probe "probe" { calibration { /* ... */ }; }
}

overlay "plate-smooth" {
    eddy-probe "probe" { calibration { /* ... */ }; }
}
```

**`saved-data`** holds the results that belong to no other overlay. The
name is reserved: this overlay may be written only in this file. It is
loaded before the first bring-up and never unloaded, so it may hold any
setting, overridable or not, and may use `remove`.

**Any other overlay** in the file adds to the overlay of the same name in
the config. The blocks of the two are kept apart and applied one after the
other, the config's first. They are not merged into one block beforehand,
because a `depends-on` guards the whole block it stands in: a calibration
that no longer fits must not take the user's `tap` settings with it.

An overlay may also exist in the saved data alone. `OVERLAY
CREATE=plate-smooth` writes an empty one there and loads it, and a front
end can offer the same as a button. A new plate then needs no edit of the
config. An existing name or alias is refused.

A new overlay changes nothing (user decision 2026-12-28), so a new plate
uses the eddy calibration below it until one is saved into its overlay.
Calibrate a plate that differs before homing Z with the probe on it. Or
write `eddy-probe "<name>" { calibration; }` in its overlay, so that
homing is refused until then. `CREATE` has no option for this.

**`depends-on`** inside an overlay is checked when the overlay is applied,
against the config with the overlays below it. A skipped block gives its
warning then, in the answer to the command and in the event log.

A skipped block that holds a `calibration` leaves the probe not
calibrated, unless a block applied later brings one that fits. Otherwise
the calibration below it, made on another plate, would stay in force after
a change of the chip settings. In `saved-data`, which is the lowest
overlay, the effect is the same: there may be a calibration in the config
below it.

A `calibration` always replaces the one below it whole. An incomplete one
is an error.

### Where a calibration is saved

| loaded | destination |
|---|---|
| only `saved-data` | `saved-data` |
| others as well | the user names one: `saved-data` or a loaded overlay |

* A result whose setting is not overridable, such as a heater's `control`,
  can only go to `saved-data`. Nothing is asked.
* `ks` takes `--save-to <overlay>`, the API a field of the same meaning.
  The front ends ask, with the loaded overlays to choose from and none
  selected.
* Without a destination the calibration is refused **before it starts**,
  and the refusal lists the choices.
* A destination hidden by a later overlay that sets the same value is
  refused, also before the start, since the result would not be in force.
* Saving the live Z offset, or the tap's measured sensitivity, follows the
  same rule. For the live Z offset the user also says which setting takes
  it: the probe's `tap` `adjust`, or `gcode-offset` `z`.

A guess would be dangerous here. After a start macro the last overlay
loaded is usually the filament. A calibration saved there would be used
the next time that filament prints, on whatever plate is on the bed, and
the nozzle could be driven into it.

### Existing files

Today's saved data has its results at the top level. At the first start
`ks-printer` puts them into `overlay "saved-data" { }`, keeping the text
and its comments, and writes the file atomically. Programs that only read
the config, such as `ks-printer check`, take top-level nodes in the file as
part of `saved-data` and say so in a note.

## 7. After a restart

The loaded overlays and their order are kept in the printer's state
directory and loaded again at the next start, so an overlay meant to stay
loaded stays. A reload of the config, a reconnect and the end of a print
keep them too. A name that the config no longer has is skipped with a
warning.

Kiseki cannot see that a plate was changed while the printer was off. The
front ends show the loaded overlays beside the homing state, and a start
macro that loads its plate corrects the list before homing.

## 8. API and front ends

* The state document lists all overlays, with their aliases, and the names
  of the loaded ones in order.
* The API has a method with the meaning of the `OVERLAY` command.
* The web page, the terminal interface and the touchscreen show the loaded
  overlays, load and unload them, and create one.
* The `printer` object of macros has the names of the loaded overlays.
* `ks-printer check --effective` takes `--overlay <name>`, repeatable, and
  prints the config with those overlays, each value with its file and
  line.
* The Setup page offers only overridable settings inside an overlay. The
  marks are part of the config schema, and the reference documentation
  shows them.

## 9. Safety

| hazard | bound |
|---|---|
| the calibration of another plate is used | a plate's calibration that no longer fits leaves the probe not calibrated; a change of calibration makes Z unhomed; a name that is not found stops the print unless `OPTIONAL=1`; the destination of a calibration is never guessed |
| the plate on the bed is not the one loaded | not detected; the loaded overlays are shown, and the start macro names its plate |
| a print goes on after its calibration changed | Z is unhomed, so the next move of Z is refused and the print stops |
| an overlay raises a safety limit | limits of axes, motors and heaters are not overridable |
| two overlays are valid alone and wrong together | the combined config is checked before anything changes; the command fails |

## 10. Stages

1. Built: the `overlay` node, names and aliases, the marks in the schema,
   the check of each overlay, `check --overlay`. `ks-fw` ignores it. Only
   the eddy probe's `calibration` is marked. Each later stage marks the
   settings it makes changeable.
2. The saved data as `overlay "saved-data"`, with the conversion of an
   existing file and saving into a named overlay.
3. Loading and unloading in the machine and the daemon: the `OVERLAY`
   command, the API, the state across a restart. The settings are
   `calibration` and `tap`.
4. The destination of calibrations, in `ks` and the API.
5. `gcode-offset` `z`, and saving the live offset to it.
6. The front ends, and the user guide with a start macro for the slicers'
   plate and filament names.
7. `pressure-advance` and `retraction`.

Stages 2 to 4 land together, so that no version can load a plate and then
save its calibration in the wrong place.

Left for later: `drive-current` in an overlay, copying a calibration from
one overlay to another, and bed meshes saved per plate.
