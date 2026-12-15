// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The panel types (docs/proposals/web-ui-proposal.md section 5). Stage 1:
// the old control page's parts, ported as they were; none has an
// advanced form yet (stage 2). A new type: a component taking
// `PanelProps`, an entry here, a line in `web/README.md`.
import type { Component } from 'svelte';
import type { Want } from '../api/objects';
import type { Known, Size } from './layout';
import type { PanelDef, PanelProps } from './types';
import './control/control.css';
import MachinePanel from './control/MachinePanel.svelte';
import JobPanel from './control/JobPanel.svelte';
import ObjectsPanel from './control/ObjectsPanel.svelte';
import JogPanel from './control/JogPanel.svelte';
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

export const PANELS: PanelDef[] = [
  def('job', 'Job', 'printing', JobPanel, s(7, 6), s(3, 3), { daemon: null, job: null, last_job: null, gcode_offset: null, factors: null }, 'The job, pause, resume, cancel; speed, flow, G-code offset'),
  def('objects', 'Objects', 'printing', ObjectsPanel, s(12, 5), s(4, 3), { job: null }, "The job's labelled objects; exclude one"),
  def('files', 'Files', 'printing', FilesPanel, s(7, 4), s(3, 2), { daemon: null, job: null }, 'G-code files: print, upload, download, delete'),
  def('macros', 'Macros', 'printing', MacrosPanel, s(12, 2), s(2, 1), { daemon: null }, "The config's visible macros as buttons"),
  def('console', 'Console', 'printing', ConsolePanel, s(7, 5), s(3, 3), { daemon: null }, 'The shared console and a line to send'),
  def(
    'machine',
    'Machine',
    'machine',
    MachinePanel,
    s(5, 6),
    s(3, 3),
    { daemon: null, machine: null, toolhead: null, 'heaters.*': null, 'fans.*': null, 'calibration.eddy': ['session'] },
    'Position, heaters, fans, motors, homing, recover, reload',
  ),
  def('jog', 'Jog', 'machine', JogPanel, s(5, 4), s(3, 3), { daemon: null, toolhead: ['homed'] }, 'Relative moves and the extruder'),
  def('events', 'Events', 'diagnostics', EventsPanel, s(5, 5), s(3, 2), {}, "The daemon's event log"),
];

const BY_TYPE = new Map(PANELS.map((p) => [p.type, p]));

export function panelDef(type: string): PanelDef | null {
  return BY_TYPE.get(type) ?? null;
}

/** What the layout document's validation needs. */
export const known: Known = (type) => {
  const d = BY_TYPE.get(type);
  return d ? { min: d.sizes.min } : null;
};
