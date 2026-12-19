// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { FORMAT, type Hello, type Record } from './types';

/** One WebSocket message or NDJSON line: a record, or null for anything
 *  this page does not know (bad JSON, an unknown `type`). Unknown fields
 *  are kept but never read. */
export function parseRecord(line: string): Record | null {
  let v: unknown;
  try {
    v = JSON.parse(line);
  } catch {
    return null;
  }
  if (typeof v !== 'object' || v === null) return null;
  const t = (v as { type?: unknown }).type;
  switch (t) {
    case 'hello':
    case 'snap':
    case 'event':
    case 'load_cell':
    case 'backlog_end':
    case 'monitor':
      return v as Record;
    default:
      return null;
  }
}

/** Why a hello cannot be shown, or null when it can. */
export function formatProblem(h: Hello): string | null {
  if (h.format === FORMAT) return null;
  return `The monitor sends telemetry format ${h.format}; this page understands format ${FORMAT}. ` +
    'Rebuild the web app from the same Kiseki version as the host (see web/README.md).';
}

/** Parse NDJSON (the `/history` answer). */
export function parseLines(text: string): Record[] {
  const out: Record[] = [];
  for (const l of text.split('\n')) {
    if (l.trim() === '') continue;
    const r = parseRecord(l);
    if (r) out.push(r);
  }
  return out;
}
