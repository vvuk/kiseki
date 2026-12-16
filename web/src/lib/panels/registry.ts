// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The panel types (docs/proposals/web-ui-proposal.md section 5), stage 2:
// the printing and machine panels in `printing/` (Job, Temperatures, Live
// tune, Toolhead in part A; Objects, Console, Files, Macros, Machine,
// Fans and outputs in part B); Events is the old control page's part as
// stage 1 ported it. A new type: a component taking `PanelProps`, an
// entry here, a line in `web/README.md`.
import type { Component } from 'svelte';
import type { Objects, Want } from '../api/objects';
import type { Known, Size } from './layout';
import type { PanelDef, PanelProps } from './types';
import './control/control.css';
import './printing/printing.css';
import JobPanel from './printing/JobPanel.svelte';
import TemperaturesPanel from './printing/TemperaturesPanel.svelte';
import LiveTunePanel from './printing/LiveTunePanel.svelte';
import ToolheadPanel from './printing/ToolheadPanel.svelte';
import ObjectsPanel from './printing/ObjectsPanel.svelte';
import FilesPanel from './printing/FilesPanel.svelte';
import MacrosPanel from './printing/MacrosPanel.svelte';
import ConsolePanel from './printing/ConsolePanel.svelte';
import MachinePanel from './printing/MachinePanel.svelte';
import FansPanel from './printing/FansPanel.svelte';
import EventsPanel from './control/EventsPanel.svelte';

const always = () => true;
const s = (w: number, h: number): Size => ({ w, h });

function def(
  type: string,
  title: string,
  group: PanelDef['group'],
  component: Component<PanelProps>,
  basic: Size,
  min: Size,
  want: Want,
  blurb: string,
): PanelDef {
  return { type, title, group, component, sizes: { basic, advanced: basic, min }, hasAdvanced: false, defaults: {}, want, available: always, blurb };
}

/** A type with a basic and an advanced view. */
function def2(
  type: string,
  title: string,
  group: PanelDef['group'],
  component: Component<PanelProps>,
  basic: Size,
  advanced: Size,
  min: Size,
  want: Want,
  blurb: string,
): PanelDef {
  return { ...def(type, title, group, component, basic, min, want, blurb), sizes: { basic, advanced, min }, hasAdvanced: true };
}

export const PANELS: PanelDef[] = [
  def2('job', 'Job', 'printing', JobPanel, s(4, 5), s(4, 8), s(3, 4), { daemon: null, job: null, last_job: null, factors: null }, 'The job: progress, times, pause, resume, cancel; its report'),
  def2(
    'temperatures',
    'Temperatures',
    'printing',
    TemperaturesPanel,
    s(5, 5),
    s(5, 9),
    s(3, 3),
    { daemon: null, 'heaters.*': null, 'sensors.*': null, job: ['state', 'elapsed_s', 'paused_s'], 'calibration.eddy': ['session'] },
    'Heaters and sensors: targets, presets, all off; the chart',
  ),
  def2(
    'livetune',
    'Live tune',
    'printing',
    LiveTunePanel,
    s(3, 5),
    s(4, 10),
    s(3, 5),
    { daemon: null, job: ['state', 'id'], gcode_offset: null, factors: null, toolhead: ['part_fan'], 'fans.*': null, motion: ['velocity', 'accel', 'square_corner_velocity'], config: ['kinematics'], shaper: null },
    'Z offset, speed, flow, part fan; pressure advance, limits',
  ),
  def2('objects', 'Objects', 'printing', ObjectsPanel, s(3, 4), s(5, 6), s(3, 3), { job: null }, "The job's labelled objects on the plate; exclude one"),
  def2('files', 'Files', 'printing', FilesPanel, s(5, 4), s(6, 6), s(3, 3), { daemon: null, job: ['state', 'name'], files: null }, 'G-code files: print, upload (or drop), download, delete'),
  def2('macros', 'Macros', 'printing', MacrosPanel, s(3, 4), s(4, 6), s(2, 2), { daemon: null }, "The config's macros as buttons by group, with a form for parameters"),
  def2('console', 'Console', 'printing', ConsolePanel, s(5, 4), s(6, 6), s(3, 3), { daemon: null }, 'The shared console with the events; a line to send'),
  def2(
    'toolhead',
    'Toolhead',
    'machine',
    ToolheadPanel,
    s(4, 4),
    s(5, 8),
    s(3, 4),
    { daemon: null, toolhead: null, machine: ['motor_position', 'mesh_correction'], config: ['axes'], 'heaters.*': ['temp'] },
    'Position, jog, home, extrude; motors, endstops',
  ),
  def2(
    'machine',
    'Machine',
    'machine',
    MachinePanel,
    s(4, 4),
    s(6, 8),
    s(3, 4),
    { daemon: null, config: ['ok', 'file', 'errors'], machine: ['state', 'reason', 'release_in_s', 'fault_released', 'age_s'], toolhead: ['homed'], 'devices.*': null, 'steppers.*': null },
    'Devices, links, homed axes; recover, reconnect, reload; daemon and clocks',
  ),
  {
    ...def('fans', 'Fans and outputs', 'machine', FansPanel, s(3, 4), s(3, 3), { daemon: null, 'fans.*': null, 'leds.*': null }, 'Every fan (a slider, or its rule), LEDs shown'),
    probe: { 'fans.*': ['rule'], 'leds.*': ['kind'] },
    available: (o: Objects) => o.members('fans').length > 0 || o.members('leds').length > 0,
  },
  def('events', 'Events', 'diagnostics', EventsPanel, s(5, 5), s(3, 2), {}, "The daemon's event log"),
];

const BY_TYPE = new Map(PANELS.map((p) => [p.type, p]));

export function panelDef(type: string): PanelDef | null {
  return BY_TYPE.get(type) ?? null;
}

/** What the layout document's validation needs. */
export const known: Known = (type) => {
  const d = BY_TYPE.get(type);
  return d ? { min: d.sizes.min, advanced: d.hasAdvanced ? d.sizes.advanced : undefined } : null;
};
