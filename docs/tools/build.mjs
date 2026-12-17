// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Static HTML site for the Kiseki Markdown guides.
//
//   node build.mjs [--out DIR] [--repo-url URL] [SET ...]
//
// A SET is a directory under docs/ that holds a README.md (its contents
// page) and chapter files; the default sets are `user` and `dev`. A file
// whose number carries a letter (`03a-...md`) is a sub-page of the chapter
// with that number (`03-...md`): the sidebar lists it under its chapter. The
// Markdown stays the source of truth: nothing here needs anything in the
// .md files beyond standard Markdown and fenced `mermaid` blocks.
//
// The output works offline from the file system: fonts are embedded in the
// stylesheet, the Mermaid runtime is copied next to it, and no page makes a
// network request.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import MarkdownIt from 'markdown-it';
import hljs from 'highlight.js/lib/core';
import rust from 'highlight.js/lib/languages/rust';
import bash from 'highlight.js/lib/languages/bash';
import ini from 'highlight.js/lib/languages/ini';
import json from 'highlight.js/lib/languages/json';

const require = createRequire(import.meta.url);
const here = path.dirname(fileURLToPath(import.meta.url));
const docsDir = path.resolve(here, '..');

// ------------------------------------------------------------ arguments

const args = process.argv.slice(2);
let outDir = path.join(docsDir, '_site');
// Base URL for links into the repository (a published site has no
// repository beside it), e.g. https://host/owner/repo/blob/main. A bare
// https://github.com/owner/repo is taken as its main branch.
let repoUrl = null;
const setDirs = [];
for (let i = 0; i < args.length; i++) {
  if (args[i] === '--out') outDir = path.resolve(args[++i]);
  else if (args[i] === '--repo-url') repoUrl = args[++i].replace(/\/+$/, '');
  else setDirs.push(args[i]);
}
if (repoUrl && /^https:\/\/github\.com\/[^/]+\/[^/]+$/.test(repoUrl)) repoUrl += '/blob/main';
if (setDirs.length === 0) setDirs.push('user', 'dev');

// Names shown for known sets; any other directory is titled by its README.
const SET_BLURB = {
  user: 'Building, flashing and running Kiseki as it is today.',
  dev: 'How the code is structured, where the pieces are, how data flows.',
};

// ------------------------------------------------------------ highlighting

hljs.registerLanguage('rust', rust);
hljs.registerLanguage('bash', bash);
hljs.registerLanguage('toml', ini);
hljs.registerLanguage('json', json);
// KDL (board files, printer configs): comments, strings, numbers,
// `#true`/`#false`, node names at the start of a line, `prop=`.
hljs.registerLanguage('kdl', () => ({
  name: 'KDL',
  contains: [
    hljs.C_LINE_COMMENT_MODE,
    hljs.C_BLOCK_COMMENT_MODE,
    hljs.QUOTE_STRING_MODE,
    { className: 'literal', begin: /#(true|false|null)\b/ },
    { className: 'number', begin: /\b0x[0-9a-fA-F_]+\b|-?\b\d[\d_]*(\.\d+)?\b/ },
    { className: 'attr', begin: /[A-Za-z][\w-]*(?==)/ },
    { className: 'keyword', begin: /^\s*[A-Za-z][\w-]*/, relevance: 0 },
    { className: 'keyword', begin: /(?<=[;{]\s*)[A-Za-z][\w-]*/, relevance: 0 },
  ],
}));
// G-code: comments, the command word, parameter letters.
hljs.registerLanguage('gcode', () => ({
  name: 'G-code',
  case_insensitive: true,
  contains: [
    { className: 'comment', begin: /;/, end: /$/ },
    { className: 'comment', begin: /\(/, end: /\)/ },
    { className: 'keyword', begin: /^\s*(N\d+\s+)?([GMT]\d+(\.\d+)?|[A-Z_]{3,})/ },
    { className: 'attr', begin: /\b[A-Z](?=[-+.\d])/ },
    { className: 'number', begin: /[-+]?\d*\.?\d+/ },
  ],
}));
// Node classes the diagrams may use (`:::host` in the Markdown) and the
// words of the key under a diagram. Colours: site.css (`--<kind>` and
// `--<kind>-bg`); site.js applies them inside the rendered SVG.
const KINDS = {
  host: 'host',
  device: 'device',
  wire: 'wire',
  motionctx: 'motion interrupt',
  irqctx: 'peripheral interrupts',
  threadctx: 'thread mode',
};
const LANG_ALIAS = { sh: 'bash', shell: 'bash', rs: 'rust' };

const esc = (s) =>
  s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

function highlight(code, lang) {
  const l = LANG_ALIAS[lang] || lang;
  if (l && hljs.getLanguage(l)) {
    return hljs.highlight(code, { language: l, ignoreIllegals: true }).value;
  }
  return esc(code);
}

// ------------------------------------------------------------ markdown

function slugify(text, used) {
  let s = text
    .toLowerCase()
    .replace(/`/g, '')
    .replace(/[^\p{L}\p{N}]+/gu, '-')
    .replace(/^-+|-+$/g, '');
  if (!s) s = 'section';
  let out = s;
  for (let n = 2; used.has(out); n++) out = `${s}-${n}`;
  used.add(out);
  return out;
}

const inlineText = (tok) =>
  (tok.children || [])
    .filter((c) => c.type === 'text' || c.type === 'code_inline')
    .map((c) => c.content)
    .join('');

function makeRenderer() {
  const md = new MarkdownIt({ html: false, linkify: false, typographer: false });

  // Fenced blocks: Mermaid diagrams become figures the page script renders;
  // everything else is highlighted at build time.
  md.renderer.rules.fence = (tokens, idx) => {
    const tok = tokens[idx];
    const lang = (tok.info || '').trim().split(/\s+/)[0];
    if (lang === 'mermaid') {
      const src = tok.content.trim();
      const kinds = Object.keys(KINDS).filter((k) => src.includes(`:::${k}`));
      const legend = kinds.length
        ? `<figcaption class="legend">${kinds
            .map((k) => `<span class="key key-${k}">${KINDS[k]}</span>`)
            .join('')}</figcaption>`
        : '';
      return (
        `<figure class="diagram"><div class="diagram-canvas" role="img" aria-label="Diagram">` +
        `<pre class="mermaid-src">${esc(src)}</pre></div>${legend}</figure>\n`
      );
    }
    const label = lang && lang !== 'text' ? ` data-lang="${esc(lang)}"` : '';
    return `<pre class="code"${label}><code>${highlight(tok.content, lang)}</code></pre>\n`;
  };

  // Tables scroll sideways inside their own box instead of the page.
  md.renderer.rules.table_open = () => '<div class="table-wrap"><table>\n';
  md.renderer.rules.table_close = () => '</table></div>\n';

  // Blockquotes are the guides' status notes.
  md.renderer.rules.blockquote_open = () => '<blockquote class="note">\n';

  return md;
}

/// Render one Markdown file. `ctx`: { srcFile, outFile, pages (src -> out) }.
function renderPage(md, text, ctx) {
  const env = {};
  const tokens = md.parse(text, env);
  const used = new Set();
  const toc = [];
  let title = null;

  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i];
    if (t.type === 'heading_open') {
      const inline = tokens[i + 1];
      const level = Number(t.tag.slice(1));
      const txt = inlineText(inline);
      if (level === 1 && title === null) {
        title = txt;
        // The page template sets the title itself.
        t.hidden = true;
        inline.children = [];
        inline.content = '';
        tokens[i + 2].hidden = true;
        t.attrSet('data-title', '1');
        continue;
      }
      const id = slugify(txt, used);
      t.attrSet('id', id);
      if (level === 2 || level === 3) toc.push({ level, id, text: txt });
      // A quiet anchor after the heading text.
      const a = new t.constructor('html_inline', '', 0);
      a.content = ` <a class="anchor" href="#${id}" aria-label="Link to this section">#</a>`;
      inline.children.push(a);
    }
    if (t.type === 'inline') {
      for (const c of t.children || []) {
        if (c.type === 'link_open') {
          const href = c.attrGet('href');
          const r = rewriteLink(href, ctx);
          c.attrSet('href', r.href);
          if (r.kind) c.attrJoin('class', r.kind);
        }
      }
    }
  }
  // html_inline tokens are only the anchors made above (html: false keeps
  // source HTML escaped), so allow the renderer to emit them.
  md.renderer.rules.html_inline = (toks, idx) => toks[idx].content;
  let html = md.renderer.render(tokens, md.options, env);
  // The hidden h1 leaves an empty element in some cases; drop it.
  html = html.replace(/<h1[^>]*data-title="1"[^>]*><\/h1>\n?/, '');
  return { html, toc, title: title || path.basename(ctx.srcFile) };
}

function rewriteLink(href, ctx) {
  if (!href || /^[a-z][a-z0-9+.-]*:/i.test(href)) return { href, kind: 'external' };
  if (href.startsWith('#')) return { href };
  const [p, frag] = href.split('#');
  const target = path.resolve(path.dirname(ctx.srcFile), p);
  const out = ctx.pages.get(target);
  if (out) {
    let rel = path.relative(path.dirname(ctx.outFile), out);
    return { href: rel + (frag ? `#${frag}` : '') };
  }
  // Anything else (source files, other documents) stays a link into the
  // repository, relative to where the page is written.
  // GitHub shows a file under /blob/ and a directory under /tree/.
  const isDir = fs.existsSync(target) && fs.statSync(target).isDirectory();
  const base = repoUrl && isDir ? repoUrl.replace(/\/blob\/([^/]+)$/, '/tree/$1') : repoUrl;
  let rel = repoUrl
    ? `${base}/${path.relative(path.resolve(docsDir, '..'), target).split(path.sep).join('/')}`
    : path.relative(path.dirname(ctx.outFile), target);
  return { href: rel + (frag ? `#${frag}` : ''), kind: 'repo' };
}

// ------------------------------------------------------------ site model

function loadSets() {
  const sets = [];
  for (const dir of setDirs) {
    const abs = path.join(docsDir, dir);
    if (!fs.existsSync(path.join(abs, 'README.md'))) {
      console.error(`docs/${dir}: no README.md, skipped`);
      continue;
    }
    const files = fs
      .readdirSync(abs)
      .filter((f) => f.endsWith('.md') && f !== 'README.md')
      .sort();
    const pages = [{ src: path.join(abs, 'README.md'), out: path.join(outDir, dir, 'index.html'), index: true }];
    // `03a-x.md` is a sub-page of the chapter `03-y.md`, when there is one.
    const chapters = new Map();
    for (const f of files) {
      const page = {
        src: path.join(abs, f),
        out: path.join(outDir, dir, f.replace(/\.md$/, '.html')),
        parent: null,
        children: [],
      };
      const m = /^(\d+)([a-z]?)-/.exec(f);
      if (m && !m[2]) chapters.set(m[1], page);
      if (m && m[2] && chapters.has(m[1])) {
        page.parent = chapters.get(m[1]);
        page.parent.children.push(page);
      }
      pages.push(page);
    }
    sets.push({ dir, pages });
  }
  return sets;
}

/// "4. Motion" -> { num: "4", name: "Motion" }; a sub-page's "4a. Rings"
/// -> { num: "4a", name: "Rings" }.
function splitTitle(title) {
  const m = /^(\d+[a-z]?)\.\s+(.*)$/.exec(title);
  return m ? { num: m[1], name: m[2] } : { num: null, name: title };
}

// ------------------------------------------------------------ assets

function fontFace(family, file, weight, style, range) {
  const data = fs.readFileSync(require.resolve(file)).toString('base64');
  return (
    `@font-face{font-family:'${family}';font-style:${style};font-weight:${weight};font-display:swap;` +
    `src:url(data:font/woff2;base64,${data}) format('woff2');` +
    (range ? `unicode-range:${range};` : '') +
    `}\n`
  );
}

const LATIN =
  'U+0000-00FF,U+0131,U+0152-0153,U+02BB-02BC,U+02C6,U+02DA,U+02DC,U+0304,U+0308,U+0329,U+2000-206F,U+20AC,U+2122,U+2191,U+2193,U+2212,U+2215,U+FEFF,U+FFFD';

function buildFonts() {
  const ssf = '@fontsource-variable/source-serif-4/files/source-serif-4-latin-opsz-';
  const atk = '@fontsource-variable/atkinson-hyperlegible-next/files/atkinson-hyperlegible-next-latin-wght-';
  const cm = '@fontsource/commit-mono/files/commit-mono-latin-';
  return [
    fontFace('Source Serif 4', `${ssf}normal.woff2`, '200 900', 'normal', LATIN),
    fontFace('Source Serif 4', `${ssf}italic.woff2`, '200 900', 'italic', LATIN),
    fontFace('Atkinson Hyperlegible Next', `${atk}normal.woff2`, '200 800', 'normal', LATIN),
    fontFace('Atkinson Hyperlegible Next', `${atk}italic.woff2`, '200 800', 'italic', LATIN),
    fontFace('Commit Mono', `${cm}400-normal.woff2`, '400', 'normal', LATIN),
    fontFace('Commit Mono', `${cm}400-italic.woff2`, '400', 'italic', LATIN),
    fontFace('Commit Mono', `${cm}700-normal.woff2`, '700', 'normal', LATIN),
  ].join('');
}

function writeAssets() {
  const assets = path.join(outDir, 'assets');
  fs.mkdirSync(path.join(assets, 'licences'), { recursive: true });
  const css = fs.readFileSync(path.join(here, 'site.css'), 'utf8');
  fs.writeFileSync(path.join(assets, 'site.css'), buildFonts() + css);
  fs.copyFileSync(path.join(here, 'site.js'), path.join(assets, 'site.js'));
  fs.copyFileSync(require.resolve('mermaid/dist/mermaid.min.js'), path.join(assets, 'mermaid.min.js'));
  const lic = [
    ['SourceSerif4-OFL.txt', '@fontsource-variable/source-serif-4/LICENSE'],
    ['AtkinsonHyperlegibleNext-OFL.txt', '@fontsource-variable/atkinson-hyperlegible-next/LICENSE'],
    ['CommitMono-OFL.txt', '@fontsource/commit-mono/LICENSE'],
    ['mermaid-MIT.txt', 'mermaid/LICENSE'],
    ['highlight.js-BSD-3-Clause.txt', 'highlight.js/LICENSE'],
  ];
  for (const [name, file] of lic) {
    const pkgDir = path.join(here, 'node_modules', ...file.split('/').slice(0, -1));
    fs.copyFileSync(path.join(pkgDir, 'LICENSE'), path.join(assets, 'licences', name));
  }
}

// ------------------------------------------------------------ templates

const ICON = {
  menu: '<svg viewBox="0 0 20 20" width="20" height="20" aria-hidden="true"><path d="M3 5h14M3 10h14M3 15h14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
  theme:
    '<svg viewBox="0 0 20 20" width="18" height="18" aria-hidden="true"><circle cx="10" cy="10" r="6.2" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M10 3.8a6.2 6.2 0 0 1 0 12.4z" fill="currentColor"/></svg>',
};

function sidebar(sets, current, rel) {
  let h = `<nav class="sidebar" id="sidebar" aria-label="Documents">
<a class="brand" href="${rel('index.html')}"><span class="brand-name">Kiseki</span><span class="brand-sub">documentation</span></a>\n`;
  for (const set of sets) {
    const idx = set.pages[0];
    const here = (p) => (p === current ? ' aria-current="page"' : '');
    h += `<section class="nav-set"><a class="nav-set-title" href="${rel(idx.outRel)}"${here(idx)}>${esc(idx.title)}</a><ol>\n`;
    const item = (p) => {
      const { num, name } = splitTitle(p.title);
      return `<a href="${rel(p.outRel)}"${here(p)}>${num ? `<span class="n">${num}</span>` : ''}<span>${esc(name)}</span></a>`;
    };
    for (const p of set.pages.slice(1)) {
      if (p.parent) continue;
      if (p.children.length === 0) {
        h += `<li>${item(p)}</li>\n`;
        continue;
      }
      // A chapter with sub-pages: they show while the reader is in it.
      const open = p === current || p.children.includes(current);
      h += `<li class="has-sub${open ? ' open' : ''}">${item(p)}<ol class="sub">\n`;
      for (const c of p.children) h += `<li>${item(c)}</li>\n`;
      h += `</ol></li>\n`;
    }
    h += `</ol></section>\n`;
  }
  h += `<div class="sidebar-foot"><button class="theme-toggle" type="button" data-theme-toggle>${ICON.theme}<span data-theme-label>Dark theme</span></button></div>
</nav>`;
  return h;
}

function tocHtml(toc) {
  if (toc.length < 2) return '';
  let h = '<nav class="toc" aria-label="On this page"><p class="toc-title">On this page</p><ol>\n';
  for (const t of toc) {
    h += `<li class="l${t.level}"><a href="#${t.id}">${esc(t.text)}</a></li>\n`;
  }
  return h + '</ol></nav>';
}

function pageHtml({ sets, set, page, prev, next }) {
  const rel = (p) => path.relative(path.dirname(page.out), path.join(outDir, p)) || '.';
  const { num, name } = splitTitle(page.title);
  const setTitle = set ? set.pages[0].title : '';
  const head = page.index
    ? `<header class="page-head"><h1>${esc(page.title)}</h1><div class="ticks" aria-hidden="true"></div></header>`
    : `<header class="page-head${num ? ' numbered' : ''}">` +
      `<p class="crumb"><a href="index.html">${esc(setTitle)}</a>` +
      (page.parent
        ? `<span class="crumb-sep" aria-hidden="true">/</span><a href="${path.basename(page.parent.out)}">${esc(splitTitle(page.parent.title).name)}</a>`
        : '') +
      `</p>` +
      `<h1>${num ? `<span class="chapter-num">${num}</span>` : ''}<span>${esc(name)}</span></h1>` +
      `<div class="ticks" aria-hidden="true"></div></header>`;
  const pn = (p, cls, label) =>
    p
      ? `<a class="${cls}" href="${path.relative(path.dirname(page.out), p.out)}"><span class="pn-label">${label}</span><span class="pn-title">${esc(p.title)}</span></a>`
      : `<span class="${cls} empty"></span>`;
  const pager = prev || next ? `<nav class="pager" aria-label="Chapters">${pn(prev, 'prev', 'Previous')}${pn(next, 'next', 'Next')}</nav>` : '';
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(page.title)} | Kiseki</title>
<script>try{var t=localStorage.getItem('kiseki-docs-theme');if(t)document.documentElement.dataset.theme=t}catch(e){}</script>
<link rel="stylesheet" href="${rel('assets/site.css')}">
</head>
<body>
<a class="skip" href="#content">Skip to the text</a>
<header class="topbar"><button class="menu" type="button" data-menu aria-controls="sidebar" aria-expanded="false" aria-label="Documents">${ICON.menu}</button><a class="topbar-title" href="${rel('index.html')}">Kiseki documentation</a><button class="theme-toggle icon-only" type="button" data-theme-toggle aria-label="Switch theme">${ICON.theme}</button></header>
<div class="layout">
${sidebar(sets, page, rel)}
<main id="content">
<article>
${head}
${page.html}
${pager}
</article>
</main>
${tocHtml(page.toc)}
</div>
<dialog class="zoom" data-zoom><button type="button" class="zoom-close" data-zoom-close>Close</button><div class="zoom-canvas" data-zoom-canvas></div></dialog>
<script src="${rel('assets/mermaid.min.js')}"></script>
<script src="${rel('assets/site.js')}"></script>
</body>
</html>
`;
}

function homeHtml(sets) {
  let cols = '';
  for (const set of sets) {
    const idx = set.pages[0];
    cols += `<section class="contents"><h2><a href="${idx.outRel}">${esc(idx.title)}</a></h2>
<p class="blurb">${esc(SET_BLURB[set.dir] || '')}</p><ol>\n`;
    for (const p of set.pages.slice(1)) {
      const { num, name } = splitTitle(p.title);
      cols += `<li${p.parent ? ' class="sub"' : ''}><a href="${p.outRel}"><span class="n">${num || ''}</span><span>${esc(name)}</span></a></li>\n`;
    }
    cols += '</ol></section>\n';
  }
  const page = { out: path.join(outDir, 'index.html'), title: 'Kiseki documentation', toc: [], index: true };
  page.html = `<p class="lede">Kiseki is a 3D-printer control stack in Rust: a host program on a small Linux machine and firmware on the printer's microcontroller boards. These pages are built from the Markdown files in <code>docs/</code>, which remain the source.</p>
<div class="contents-grid">${cols}</div>`;
  return pageHtml({ sets, set: null, page, prev: null, next: null });
}

// ------------------------------------------------------------ build

function main() {
  const sets = loadSets();
  if (sets.length === 0) {
    console.error('nothing to build');
    process.exit(1);
  }
  const pages = new Map();
  for (const s of sets) for (const p of s.pages) pages.set(p.src, p.out);

  fs.rmSync(outDir, { recursive: true, force: true });
  fs.mkdirSync(outDir, { recursive: true });
  writeAssets();

  let diagrams = 0;
  for (const s of sets) {
    for (const p of s.pages) {
      const md = makeRenderer();
      const text = fs.readFileSync(p.src, 'utf8');
      const r = renderPage(md, text, { srcFile: p.src, outFile: p.out, pages });
      Object.assign(p, r);
      p.outRel = path.relative(outDir, p.out);
      diagrams += (r.html.match(/class="diagram"/g) || []).length;
    }
  }
  let count = 0;
  for (const s of sets) {
    fs.mkdirSync(path.join(outDir, s.dir), { recursive: true });
    s.pages.forEach((p, i) => {
      // Reading order: contents page, then the chapters.
      const prev = i > 0 ? s.pages[i - 1] : null;
      const next = i + 1 < s.pages.length ? s.pages[i + 1] : null;
      fs.writeFileSync(p.out, pageHtml({ sets, set: s, page: p, prev, next }));
      count++;
    });
  }
  // A set's images (docs/<set>/images/) go beside its pages, so a
  // Markdown image `images/x.png` works the same in the site.
  for (const s of sets) {
    const img = path.join(docsDir, s.dir, 'images');
    if (fs.existsSync(img)) fs.cpSync(img, path.join(outDir, s.dir, 'images'), { recursive: true });
  }
  fs.writeFileSync(path.join(outDir, 'index.html'), homeHtml(sets));
  console.log(
    `${count + 1} pages, ${diagrams} diagrams -> ${path.relative(process.cwd(), outDir) || '.'}/index.html`
  );
}

main();
