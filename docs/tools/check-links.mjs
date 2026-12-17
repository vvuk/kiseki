// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Checks the relative links of the Markdown documents: the file a link
// names must exist, and its #anchor must be a heading of that file.
//   node docs/tools/check-links.mjs [FILE_OR_DIR ...]   (default: docs README.md fw/README.md web/README.md)
// Exits 1 when a link is broken. Needs no dependencies.
import { readFileSync, existsSync, statSync, readdirSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
const roots = args.length ? args : ['docs', 'README.md', 'fw/README.md', 'web/README.md'];

function walk(p, out) {
  if (statSync(p).isDirectory()) {
    for (const e of readdirSync(p)) {
      if (e === 'node_modules' || e === '_site') continue;
      walk(join(p, e), out);
    }
  } else if (p.endsWith('.md')) out.push(p);
  return out;
}

// A heading has two anchors: GitHub's, and the one slugify() in build.mjs
// gives it on the site. They differ only for headings with punctuation.
// A link to either is accepted.
function slugs(text, used) {
  const gh = text
    .toLowerCase()
    .trim()
    .replace(/[^\p{L}\p{N}\s_-]/gu, '')
    .replace(/\s/g, '-');
  const site =
    text
      .toLowerCase()
      .replace(/[^\p{L}\p{N}]+/gu, '-')
      .replace(/^-+|-+$/g, '') || 'section';
  const n = used.get(gh) ?? 0;
  used.set(gh, n + 1);
  return [n ? `${gh}-${n}` : gh, n ? `${site}-${n + 1}` : site];
}

const stripCode = (md) => md.replace(/^(```|~~~)[\s\S]*?^\1[^\n]*$/gm, '');
const plain = (h) => h.replace(/`([^`]*)`/g, '$1').replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/[*]/g, '');

const anchors = new Map();
function anchorsOf(file) {
  if (!anchors.has(file)) {
    const used = new Map();
    const set = new Set();
    for (const m of stripCode(readFileSync(file, 'utf8')).matchAll(/^#{1,6}\s+(.*?)\s*#*$/gm)) for (const a of slugs(plain(m[1]), used)) set.add(a);
    anchors.set(file, set);
  }
  return anchors.get(file);
}

let bad = 0;
for (const file of roots.flatMap((r) => walk(resolve(root, r), []))) {
  const text = stripCode(readFileSync(file, 'utf8')).replace(/`[^`\n]*`/g, '');
  for (const m of text.matchAll(/\[[^\]]*\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g)) {
    const link = m[1];
    if (/^[a-z][a-z0-9+.-]*:/i.test(link)) continue;
    const [path, frag] = link.split('#');
    const target = path ? resolve(dirname(file), path) : file;
    const where = `${file.slice(root.length + 1)}: ${link}`;
    if (!existsSync(target)) {
      console.log(`${where}: no such file`);
      bad++;
    } else if (frag && target.endsWith('.md') && !anchorsOf(target).has(decodeURIComponent(frag))) {
      console.log(`${where}: no such heading`);
      bad++;
    }
  }
}
if (bad) console.log(`${bad} broken link${bad === 1 ? '' : 's'}`);
process.exit(bad ? 1 : 0);
