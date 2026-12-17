// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// "Before it can print" (pure, tested in checklist.test.ts): what a
// minimal printer still lacks, from the merged config and the daemon's
// diagnostics. The rules are the loader's (docs/config.md): the loader's
// errors are `required`; what only warns but a print needs (homing, an
// extruder with its hotend) is `print`; a bed heater and a part fan are
// `optional`. The loader's diagnostics stay the authority: the list is
// guidance, and an item whose components carry an error shows it.
import { argOf, axisText, childOf, clearVerify, componentKey, devicesOf, heaterText, propOf, rolesOf, stepperNodes, str, uniqueName, valueOf, verifyMarks, type BuildContext, type Merged } from './builder';
import type { Edit, OutlineNode } from './types';

export type ItemState = 'ok' | 'todo' | 'error' | 'optional';
export type Level = 'required' | 'print' | 'optional';

export type Action =
  /** Edits to this file's draft; then open the component `open`. */
  | { kind: 'edit'; label: string; edits: Edit[]; open: string | null }
  /** Open a component (its key). */
  | { kind: 'open'; label: string; key: string }
  /** Replace this file's draft with `text` (the values Setup marked were
   *  checked: its comments go). */
  | { kind: 'text'; label: string; text: string };

export interface CheckItem {
  id: string;
  label: string;
  level: Level;
  state: ItemState;
  /** What is wrong or missing, or null. */
  detail: string | null;
  action: Action | null;
}

export interface Marks {
  errors: number;
  warnings: number;
  message: string | null;
}

const q = (s: string) => JSON.stringify(s);

const add = (label: string, text: string, open: string | null): Action => ({ kind: 'edit', label, edits: [{ op: 'add-node', parent: [], index: null, text }], open });
const open = (label: string, m: Merged): Action => ({ kind: 'open', label, key: componentKey(m.name, m.arg) });

/** The link of a device is complete for its kind (`usb`: `id=` or
 *  `path=`; a UART: `path=`; CAN: `interface=` and `id=`; any:
 *  `sim=#true`). `kind` null: the board's links are not known. */
export function linkProblem(m: Merged, kind: string | null): string | null {
  const l = childOf(m.node, 'link');
  if (!l) return `device ${m.arg} has no link`;
  const has = (k: string) => l.props.some((p) => p.key === k && p.value !== '' && p.value !== null && p.value !== false);
  if (has('sim')) return null;
  const k = kind ?? (argOf(l) === 'usb' ? 'usb' : argOf(l) === 'can' ? 'can' : null);
  if (k === 'usb' && !has('id') && !has('path')) return `device ${m.arg}: link "${argOf(l)}" needs id= (the device id) or path=`;
  if (k === 'uart' && !has('path')) return `device ${m.arg}: link "${argOf(l)}" needs path= (the serial device)`;
  if (k === 'can' && !(has('interface') && has('id'))) return `device ${m.arg}: link "${argOf(l)}" needs interface= and id=`;
  return null;
}

/** The checklist of the merged config. `marks`: diagnostics per top-level
 *  index of this file. `ctx` places new components on the boards.
 *  `opts.text`: this file's text as outlined and `opts.nodes` its outline,
 *  for the values Setup marked (`SETUP_CHECK` in builder.ts). */
export function checklist(ctx: BuildContext, marks: Map<number, Marks>, opts: { formatVersion: boolean; text?: string; nodes?: OutlineNode[] | null }): CheckItem[] {
  const merged = ctx.merged;
  const items: CheckItem[] = [];
  const all = (name: string) => merged.filter((m) => m.name === name);
  const one = (name: string, arg?: string) => merged.find((m) => m.name === name && (arg === undefined || m.arg === arg));
  /** The first error on the components, if any. */
  const errorOn = (ms: (Merged | undefined)[]): { m: Merged; message: string } | null => {
    for (const m of ms) {
      const k = m?.path ? marks.get(m.path[0]) : undefined;
      if (m && k?.errors) return { m, message: k.message ?? `${m.name}${m.arg ? ` ${m.arg}` : ''} has an error` };
    }
    return null;
  };
  const push = (id: string, label: string, level: Level, problem: string | null, action: Action | null, covers: (Merged | undefined)[] = []) => {
    const err = problem ? null : errorOn(covers);
    const state: ItemState = problem ? (level === 'optional' ? 'optional' : 'todo') : err ? 'error' : 'ok';
    // An error on a component: the action opens that component.
    const act = err ? open(`Open ${err.m.name}${err.m.arg ? ` ${err.m.arg}` : ''}`, err.m) : problem ? action : null;
    items.push({ id, label, level, state, detail: problem ?? err?.message ?? null, action: act });
  };

  // The file's format.
  if (!opts.formatVersion) {
    items.push({ id: 'format', label: 'The format line, `format-version 1`', level: 'required', state: 'todo', detail: 'The first line of the file', action: { kind: 'edit', label: 'Add it', edits: [{ op: 'add-node', parent: [], index: 0, text: 'format-version 1' }], open: null } });
  }

  // A device with a board and a link.
  const devices = all('device');
  const noBoard = devices.find((d) => !str(propOf(d.node, 'board')));
  push(
    'device',
    'A device with its board',
    'required',
    !devices.length ? 'No device: the board the host drives' : noBoard ? `device ${noBoard.arg} names no board` : null,
    !devices.length ? add('Add a device', `device "main" board="" {\n    link "usb" id=""\n}`, 'device:main') : noBoard ? open(`Open device ${noBoard.arg}`, noBoard) : null,
    devices,
  );
  if (devices.length) {
    let bad: { m: Merged; why: string } | null = null;
    for (const d of devices) {
      const l = childOf(d.node, 'link');
      const r = ctx.boards.get(d.arg!);
      const kind = l ? (r?.links.find((x) => x.name === argOf(l))?.kind ?? null) : null;
      const why = linkProblem(d, kind);
      if (why) {
        bad = { m: d, why };
        break;
      }
    }
    push('link', 'Each device with its link', 'required', bad?.why ?? null, bad ? open(`Open device ${bad.m.arg}`, bad.m) : null);
  }

  // Kinematics and its roles.
  const kin = one('kinematics');
  const kind = kin ? argOf(kin.node) : null;
  const roles = rolesOf(kind);
  const limits = kin ? ['max-velocity', 'max-accel'].filter((k) => valueOf(kin.node, k) === undefined) : [];
  push(
    'kinematics',
    'Kinematics with its speed limits',
    'required',
    !kin ? 'No kinematics: nothing can move' : !kind ? 'kinematics names no kind' : limits.length ? `kinematics needs ${limits.join(' and ')}` : null,
    !kin ? add('Add kinematics', 'kinematics "cartesian" {\n    max-velocity 300\n    max-accel 3000\n}', 'kinematics') : open('Open kinematics', kin),
    // Its diagnostics are mostly about its roles: shown on the next item.
    roles ? [] : [kin],
  );
  const roleOf = new Map<string, string>();
  const stepperNames = new Set(all('stepper').map((s) => s.arg));
  if (kin && roles) {
    const roleNodes = (kin.node.children ?? []).filter((c) => [...roles, 'e'].includes(c.name));
    for (const c of roleNodes) for (const a of c.args) if (typeof a.value === 'string') roleOf.set(a.value, c.name);
    const missing = roles.filter((r) => !roleNodes.some((c) => c.name === r && c.args.length));
    // Fix: name a stepper for each missing role (an unmapped stepper of
    // a matching name, else a new one on a free socket).
    let action: Action | null = null;
    if (missing.length && kin.path) {
      const edits: Edit[] = [];
      const taken = new Set<string>();
      const created: string[] = [];
      for (const r of missing) {
        const free = all('stepper').find((s) => s.arg && !roleOf.has(s.arg) && (s.arg === `stepper-${r}` || s.arg.endsWith(`-${r}`) || s.arg === r));
        const name = free?.arg ?? uniqueName(merged, 'stepper', `stepper-${r}`);
        if (!free) {
          for (const text of stepperNodes(ctx, name, r, taken)) edits.push({ op: 'add-node', parent: [], index: null, text });
          created.push(name);
        }
        edits.push({ op: 'add-node', parent: kin.path, index: null, text: `${r} ${q(name)}` });
      }
      action = { kind: 'edit', label: `Add ${created.length ? 'steppers' : 'roles'} for ${missing.join(', ')}`, edits, open: null };
    } else if (missing.length) action = open('Open kinematics', kin);
    push('roles', `Kinematics names a stepper for ${roles.join(', ')}`, 'required', missing.length ? `No stepper named for ${missing.join(', ')}` : null, action, [kin]);

    // Each named stepper exists, with its socket and travel.
    const named = [...roleOf.keys()];
    const absent = named.filter((n) => !stepperNames.has(n));
    const incomplete = all('stepper').find((s) => named.includes(s.arg!) && (!str(propOf(s.node, 'motor')) || valueOf(s.node, 'rotation-distance') === undefined));
    let sAction: Action | null = null;
    if (absent.length) {
      const taken = new Set<string>();
      sAction = { kind: 'edit', label: `Add stepper ${absent.join(', ')}`, edits: absent.flatMap((n) => stepperNodes(ctx, n, roleOf.get(n) ?? null, taken).map((text): Edit => ({ op: 'add-node', parent: [], index: null, text }))), open: componentKey('stepper', absent[0]) };
    } else if (incomplete) sAction = open(`Open stepper ${incomplete.arg}`, incomplete);
    const covered = all('stepper').filter((s) => named.includes(s.arg!));
    if (named.length)
      push(
      'steppers',
      'Each of those steppers on a board socket',
      'required',
      !named.length ? null : absent.length ? `No stepper ${absent.join(', ')}` : incomplete ? `stepper ${incomplete.arg} needs ${!str(propOf(incomplete.node, 'motor')) ? 'motor=' : 'rotation-distance'}` : null,
      sAction ?? (covered.length ? open(`Open stepper ${covered[0].arg}`, covered[0]) : null),
      covered,
    );
    const stray = all('stepper').find((s) => s.arg && !roleOf.has(s.arg));
    if (stray) push('stray', 'Every stepper drives a role', 'required', `stepper ${stray.arg} is in no kinematics role`, open('Open kinematics', kin));
  }

  // Axes with limits; homing with an endstop.
  const axes = ['x', 'y', 'z'];
  const noAxis = axes.filter((a) => !one('axis', a));
  const noLimits = axes.map((a) => one('axis', a)).find((m) => m && (valueOf(m.node, 'position-min') === undefined || valueOf(m.node, 'position-max') === undefined));
  push(
    'axes',
    'Axes x, y and z with their limits',
    'required',
    noAxis.length ? `No axis ${noAxis.join(', ')}` : noLimits ? `axis ${noLimits.arg} needs position-min and position-max` : null,
    noAxis.length ? add(`Add axis ${noAxis[0]}`, axisText(ctx, noAxis[0]), componentKey('axis', noAxis[0])) : noLimits ? open(`Open axis ${noLimits.arg}`, noLimits) : null,
    axes.map((a) => one('axis', a)),
  );
  const present = axes.map((a) => one('axis', a)).filter((m): m is Merged => !!m);
  if (present.length) {
    const noEndstop = present.find((m) => childOf(m.node, 'homing') && !childOf(m.node, 'endstop'));
    const noHoming = present.find((m) => !childOf(m.node, 'homing'));
    push(
      'homing',
      'Homing on an endstop for each axis',
      noEndstop ? 'required' : 'print',
      noEndstop ? `axis ${noEndstop.arg} has homing but no endstop` : noHoming ? `axis ${noHoming.arg} has no homing` : null,
      noEndstop ? open(`Open axis ${noEndstop.arg}`, noEndstop) : noHoming ? open(`Open axis ${noHoming.arg}`, noHoming) : null,
    );
  }

  // The extruder: its stepper (role `e`) and its hotend.
  const ext = one('extruder');
  const eRole = kin ? (kin.node.children ?? []).find((c) => c.name === 'e' && c.args.length) : undefined;
  if (kin && roles) {
    let action: Action | null = null;
    if (!eRole && kin.path) {
      const have = all('stepper').find((s) => s.arg && !roleOf.has(s.arg) && /extru|^e$/.test(s.arg));
      const name = have?.arg ?? uniqueName(merged, 'stepper', 'extruder');
      const edits: Edit[] = [];
      if (!have) for (const text of stepperNodes(ctx, name, 'e')) edits.push({ op: 'add-node', parent: [], index: null, text });
      edits.push({ op: 'add-node', parent: kin.path, index: null, text: `e ${q(name)}` });
      action = { kind: 'edit', label: `Add the extruder stepper`, edits, open: null };
    }
    push('extruder', 'An extruder stepper (role e)', ext ? 'required' : 'print', eRole ? null : ext ? 'extruder is set but kinematics has no e role' : 'No extruder stepper', action, [ext]);
  }
  if (eRole || ext) {
    const hName = (ext && str(valueOf(ext.node, 'heater'))) || 'hotend';
    const h = one('heater', hName);
    const missingKeys = h ? ['output', 'sensor'].filter((k) => !str(propOf(h.node, k))) : [];
    const missingKids = h ? ['sensor-type', 'max-temp', 'max-target'].filter((k) => !childOf(h.node, k)) : [];
    const lack = [...missingKeys.map((k) => `${k}=`), ...missingKids];
    push(
      'hotend',
      `A hotend heater with its sensor (${hName})`,
      ext && str(valueOf(ext.node, 'heater')) ? 'required' : 'print',
      !h ? `No heater ${hName}: the extruder's heater` : lack.length ? `heater ${hName} needs ${lack.join(', ')}` : null,
      !h ? add(`Add heater ${hName}`, heaterText(ctx, 'hotend', hName), componentKey('heater', hName)) : open(`Open heater ${hName}`, h),
      [h, ext],
    );
  }

  // Optional parts.
  const bed = merged.find((m) => m.name === 'heater' && (m.arg === 'bed' || str(valueOf(m.node, 'kind')) === 'bed'));
  push('bed', 'A bed heater', 'optional', bed ? null : 'Optional', bed ? null : add('Add a bed heater', heaterText(ctx, 'bed'), componentKey('heater', uniqueName(merged, 'heater', 'bed'))), [bed]);
  const part = one('fan', 'part');
  if (eRole || ext) {
    push('part-fan', 'A part-cooling fan (part)', 'optional', part ? null : 'Optional: M106 drives the fan named part', part ? null : add('Add a part fan', `fan "part" output=${q(firstFree(ctx))}`, componentKey('fan', 'part')), [part]);
  }

  // Values Setup's presets mark (`SETUP_CHECK`): generic until the user
  // checked them against the printer, never done before. Only Setup's own
  // marks: a `// VERIFY` note of the user's or a shipped config's is theirs.
  const { text, nodes } = opts;
  if (text !== undefined && nodes) {
    for (const m of merged) {
      if (!m.path || m.path.length !== 1) continue;
      const own = nodes[m.path[0]];
      if (!own) continue;
      const lines = verifyMarks(text, own);
      if (!lines.length) continue;
      const what = `${m.name}${m.arg ? ` ${m.arg}` : ''}`;
      items.push({
        id: `verify:${componentKey(m.name, m.arg)}`,
        label: `Check the values Setup guessed for ${what}`,
        level: 'print',
        state: 'todo',
        detail: `Generic, not known for your printer: ${lines.join('; ')}`,
        action: { kind: 'text', label: 'I checked these values', text: clearVerify(text, own) },
      });
    }
  }
  return items;
}

function firstFree(ctx: BuildContext): string {
  const devs = devicesOf(ctx.merged);
  for (const d of devs) {
    const r = ctx.boards.get(d.name);
    const used = new Set(ctx.merged.filter((m) => m.name === 'fan').map((m) => str(propOf(m.node, 'output'))));
    const o = r?.pwm_outputs.find((x) => !used.has(`${d.name}:${x.name}`));
    if (o) return `${d.name}:${o.name}`;
  }
  return `${devs[0]?.name ?? 'main'}:FAN0`;
}

/** Counts for a summary line: done of the required and print items. */
export function progress(items: CheckItem[]): { done: number; total: number; open: number } {
  const need = items.filter((i) => i.level !== 'optional');
  const done = need.filter((i) => i.state === 'ok').length;
  return { done, total: need.length, open: need.length - done };
}
