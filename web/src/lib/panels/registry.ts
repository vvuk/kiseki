// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The panel types (docs/proposals/web-ui-proposal.md section 5). Stage 2
// part A: Job, Temperatures, Live tune and Toolhead redesigned, each with
// a basic and an advanced view (`printing/`); the others are the old
// control page's parts as stage 1 ported them (part B redesigns them). A
// new type: a component taking `PanelProps`, an entry here, a line in
// `web/README.md`.
import type { Component } from 'svelte';
import type { Want } from '../api/objects';
import type { Known, Size } from './layout';
import type { PanelDef, PanelProps } from './types';
import './control/control.css';
import MachinePanel from './control/MachinePanel.svelte';
import './printing/printing.css';
import JobPanel from './printing/JobPanel.svelte';
import TemperaturesPanel from './printing/TemperaturesPanel.svelte';
import LiveTunePanel from './printing/LiveTunePanel.svelte';
import ToolheadPanel from './printing/ToolheadPanel.svelte';
import ObjectsPanel from './control/ObjectsPanel.svelte';
import FilesPanel from './control/FilesPanel.svelte';
import MacrosPanel from './control/MacrosPanel.svelte';
import ConsolePanel from './control/ConsolePanel.svelte';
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
  def('objects', 'Objects', 'printing', ObjectsPanel, s(3, 4), s(3, 3), { job: null }, "The job's labelled objects; exclude one"),
  def('files', 'Files', 'printing', FilesPanel, s(5, 4), s(3, 2), { daemon: null, job: null }, 'G-code files: print, upload, download, delete'),
  def('macros', 'Macros', 'printing', MacrosPanel, s(3, 4), s(2, 1), { daemon: null }, "The config's visible macros as buttons"),
  def('console', 'Console', 'printing', ConsolePanel, s(5, 4), s(3, 3), { daemon: null }, 'The shared console and a line to send'),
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
  def(
    'machine',
    'Machine',
    'machine',
    MachinePanel,
    s(4, 4),
    s(3, 3),
    { daemon: null, machine: null, toolhead: null, 'fans.*': null },
    'Devices, position, fans, motors, homing, recover, reload',
  ),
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
