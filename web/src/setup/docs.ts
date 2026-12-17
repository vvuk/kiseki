// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The doc references of the schema (`config.md#heaters-and-fans`) shown
// on the page: the repository's `docs/*.md` are bundled with the Setup
// page, each loaded only when a reference to it is opened, and the
// section a reference names is cut out and read into blocks (a small
// Markdown reader: headings, paragraphs, lists, tables, code, inline code,
// bold and links; enough for Kiseki's docs, not a general one). Pure apart
// from `loadDoc`; tested in docs.test.ts.

export type Inline = { t: 'text' | 'code' | 'b'; text: string } | { t: 'link'; text: string; href: string };

export type Block =
  | { type: 'h'; level: number; inlines: Inline[]; id: string }
  | { type: 'p'; inlines: Inline[] }
  | { type: 'ul'; items: Inline[][] }
  | { type: 'code'; text: string }
  | { type: 'table'; head: Inline[][]; rows: Inline[][][] };

// The config reference and the docs its sections link to; not the
// project's working docs (development, test queues, decisions).
const DOCS = import.meta.glob(
  [
    '../../../docs/config.md',
    '../../../docs/board-definition.md',
    '../../../docs/thermal.md',
    '../../../docs/eddy-probe.md',
    '../../../docs/motion.md',
    '../../../docs/triggered-stops.md',
    '../../../docs/tmc2209.md',
    '../../../docs/tmc5160.md',
    '../../../docs/rp2040.md',
  ],
  { query: '?raw', import: 'default' },
) as Record<string, () => Promise<string>>;

/** The doc files bundled with the page. */
export const BUNDLED: string[] = Object.keys(DOCS).map((p) => p.slice(p.lastIndexOf('/') + 1));

/** The text of a doc by its file name (`config.md`), or null. */
export async function loadDoc(file: string): Promise<string | null> {
  const k = Object.keys(DOCS).find((p) => p.endsWith(`/docs/${file}`));
  return k ? await DOCS[k]() : null;
}

/** A doc reference split: `config.md#heaters` -> file and anchor. */
export function splitRef(ref: string): { file: string; anchor: string | null } {
  const i = ref.indexOf('#');
  return i < 0 ? { file: ref, anchor: null } : { file: ref.slice(0, i), anchor: ref.slice(i + 1) };
}

/** A heading's anchor as the repository's Markdown host makes it. */
export function slug(heading: string): string {
  return heading
    .trim()
    .toLowerCase()
    .replace(/[`*_]/g, '')
    .replace(/[^\p{L}\p{N}\s-]/gu, '')
    .replace(/\s/g, '-');
}

const HEADING = /^(#{1,6})\s+(.*)$/;

/** The lines of the section `anchor` names (its heading to the next of
 *  the same or a higher level), or the whole text. Null: no such
 *  heading. */
export function section(text: string, anchor: string | null): string | null {
  const lines = text.split('\n');
  if (!anchor) return text;
  let inCode = false;
  let start = -1;
  let level = 0;
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].startsWith('```')) inCode = !inCode;
    if (inCode) continue;
    const m = HEADING.exec(lines[i]);
    if (!m) continue;
    if (start < 0) {
      if (slug(m[2]) === anchor) {
        start = i;
        level = m[1].length;
      }
    } else if (m[1].length <= level) return lines.slice(start, i).join('\n');
  }
  return start < 0 ? null : lines.slice(start).join('\n');
}

/** Inline Markdown: code spans, bold, links; the rest text. */
export function inlines(s: string): Inline[] {
  const out: Inline[] = [];
  const re = /(`+)([\s\S]*?)\1|\*\*([^*]+)\*\*|\[([^\]]+)\]\(([^)\s]+)\)/g;
  let last = 0;
  for (let m = re.exec(s); m; m = re.exec(s)) {
    if (m.index > last) out.push({ t: 'text', text: s.slice(last, m.index) });
    if (m[1]) out.push({ t: 'code', text: m[2].trim() });
    else if (m[3] !== undefined) out.push({ t: 'b', text: m[3] });
    else out.push({ t: 'link', text: m[4], href: m[5] });
    last = m.index + m[0].length;
  }
  if (last < s.length) out.push({ t: 'text', text: s.slice(last) });
  return out;
}

const cells = (l: string) =>
  l
    .trim()
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split(/(?<!\\)\|/)
    .map((c) => inlines(c.trim().replace(/\\\|/g, '|')));

/** Markdown text as blocks. */
export function blocks(text: string): Block[] {
  const lines = text.split('\n');
  const out: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const l = lines[i];
    if (l.startsWith('```')) {
      const body: string[] = [];
      i++;
      while (i < lines.length && !lines[i].startsWith('```')) body.push(lines[i++]);
      i++;
      out.push({ type: 'code', text: body.join('\n') });
      continue;
    }
    const h = HEADING.exec(l);
    if (h) {
      out.push({ type: 'h', level: h[1].length, inlines: inlines(h[2]), id: slug(h[2]) });
      i++;
      continue;
    }
    if (/^\s*\|/.test(l)) {
      const rows: string[] = [];
      while (i < lines.length && /^\s*\|/.test(lines[i])) rows.push(lines[i++]);
      const body = rows.filter((r) => !/^\s*\|?\s*:?-{2,}/.test(r));
      out.push({ type: 'table', head: cells(body[0] ?? ''), rows: body.slice(1).map(cells) });
      continue;
    }
    if (/^\s*[*-]\s+/.test(l)) {
      const items: string[] = [];
      while (i < lines.length && lines[i].trim() !== '' && !HEADING.test(lines[i]) && !lines[i].startsWith('```')) {
        const m = /^\s*[*-]\s+(.*)$/.exec(lines[i]);
        if (m) items.push(m[1]);
        else items[items.length - 1] += ` ${lines[i].trim()}`;
        i++;
      }
      out.push({ type: 'ul', items: items.map(inlines) });
      continue;
    }
    if (l.trim() === '') {
      i++;
      continue;
    }
    const para: string[] = [];
    while (i < lines.length && lines[i].trim() !== '' && !HEADING.test(lines[i]) && !lines[i].startsWith('```') && !/^\s*\|/.test(lines[i]) && !/^\s*[*-]\s+/.test(lines[i])) para.push(lines[i++].trim());
    out.push({ type: 'p', inlines: inlines(para.join(' ')) });
  }
  return out;
}

/** A link in a doc: another doc section to open on the page (`file.md`,
 *  `file.md#x`, `#x` in the same file), or an outside address. */
export function linkTarget(href: string, file: string): { doc: string } | { url: string } | null {
  if (/^https?:\/\//.test(href)) return { url: href };
  if (href.startsWith('#')) return { doc: `${file}${href}` };
  const m = /^(?:\.\/)?([A-Za-z0-9_.-]+\.md)(#.*)?$/.exec(href);
  if (m && BUNDLED.includes(m[1])) return { doc: `${m[1]}${m[2] ?? ''}` };
  return null;
}
