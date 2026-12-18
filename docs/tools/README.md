# HTML site of the Markdown guides

The guides in `docs/user/` and `docs/dev/` are plain Markdown and are meant
to read well as such. This directory turns them into a static HTML site for
comfortable reading, with rendered diagrams, navigation and a dark theme.
The Markdown stays the source of truth; nothing in the `.md` files is
specific to the site.

## Build

```sh
docs/build-html.sh                 # docs/user and docs/dev -> docs/_site/
docs/build-html.sh --out /tmp/site # another output directory
docs/build-html.sh user dev agent  # name the sets (directories under docs/)
docs/build-html.sh --out DIR --repo-url https://HOST/OWNER/REPO/blob/main  # a site to publish
```

Needs Node 22. The first run installs the pinned dependencies with `npm ci`
(the only step that uses the network). Open `docs/_site/index.html` in a
browser; the site works from the file system and makes no network request:
the fonts are embedded in the stylesheet and the Mermaid runtime is copied
into `assets/`. `docs/_site/` and `node_modules/` are ignored by version
control.

A *set* is a directory under `docs/` with a `README.md` (its contents page)
and chapter files, ordered by file name. A chapter's title is its first
heading; a leading number ("4. Motion") becomes the chapter number.

A long chapter can be split into *sub-pages*. A file whose number carries
a letter, `03a-configuration-overview.md`, is a sub-page of the chapter
with that number, `03-printer-configuration.md`, and its title carries the
same number and letter ("3a. Configuration overview"). The sidebar lists
a chapter's sub-pages under it while the reader is in that chapter, the
home page lists them indented, and a sub-page's heading links back to its
chapter. The chapter page itself should list its sub-pages in a table, so
that the plain Markdown reads the same way.

## Checking links

```sh
node docs/tools/check-links.mjs    # every document under docs/, and the READMEs
```

Checks that every relative link names a file that exists and, where it
has an `#anchor`, a heading of that file. It needs no dependencies and
exits 1 on a broken link. Run it after renaming a chapter or a heading.

## Publishing

Links from the guides to source files and other documents are written
relative to the output directory, which only works with the repository
beside the site. For a published copy pass `--repo-url` with the address
those files are browsed at (`.../blob/main`); the links then go there. A
bare `https://github.com/OWNER/REPO` is taken as its `main` branch, and a
link to a directory goes to `/tree/`.

The published site is built and deployed by the workflow
`.github/workflows/pages.yml` (GitHub Pages with the source set to
"GitHub Actions"; no branch holds the built site). It runs on a push to
`main` that changes `docs/dev/`, `docs/user/`, `docs/tools/`,
`docs/build-html.sh` or the workflow itself, and can be started by hand
from the repository's Actions page.

## What the site does

| feature | how |
|---|---|
| navigation | a sidebar with every set and chapter, and the sub-pages of the chapter being read; a table of contents for the page; previous and next links; an anchor on every heading |
| links | links between the guides are rewritten from `.md` to `.html`; links to source files and other documents stay links into the repository |
| code | highlighted at build time (Rust, shell, TOML, JSON, and small grammars for KDL and G-code in `build.mjs`) |
| diagrams | fenced `mermaid` blocks are rendered in the browser with a theme taken from the page's colours; click one to enlarge it; a diagram that fails to parse is shown as its source |
| themes | light and dark, following the system setting, with a switch that is remembered |
| print | a print stylesheet; diagrams print in the light palette |
| small screens | the sidebar becomes a drawer below about 970 px |

## Images

A set's pictures live in its `images/` directory (`docs/user/images/`)
and are linked from the Markdown as `![alt text](images/NAME.png)`. The
build copies each set's `images/` beside its pages, so the same link
works in the site and in a plain Markdown viewer. An image is as wide as
the page's column at most, and a paragraph holding only an image may use
the full column.

The screenshots of the web interface are taken by one command, against a
simulated printer in the middle of a print:

```sh
docs/tools/screenshots.sh          # -> docs/user/images/web-*.png
```

It needs the release builds of `ks-printer` and `ks`, the web app built
(`web/dist`, `web/node_modules`), Node 22 and a Chromium for
`playwright-core` (`$CHROMIUM`, else Playwright's own download; see
`web/README.md` for the libraries it may lack). It starts its own daemon
on a private socket, data directory and port (`KISEKI_SHOTS_PORT`,
default 18781), stops it on exit, and takes about a minute and a half.
Run it when the interface changes, and look at every picture before you
commit it.

The screenshots of the touchscreen interface are drawn by `ks-gui`
itself, through its preview, from the terminal interface's test state
documents:

```sh
docs/tools/gui-screenshots.sh      # -> docs/user/images/gui-*.png
```

It needs the release build of `ks-gui`, `curl` and `python3`. A small
stand-in on a private socket answers the stop's connection, so the
screens look as on a running printer; ports from
`KISEKI_GUI_SHOTS_PORT` (default 18791) up. It taps through the screens
by the preview's touch endpoint and takes about 20 seconds. A picture
whose pixels are those of the file already there is not written
(`same-pixels.py` compares them), so a run on an unchanged interface
leaves the tree as it was. Nothing checks the pictures against the
interface by itself: rerun the script when the screens change.

## Diagram colours

A node may carry a class in the Markdown, `A["label"]:::host`. Mermaid in a
plain Markdown viewer ignores a class it has no definition for, so the
diagram renders normally there. The site colours these classes and prints a
key under the diagram:

| class | meaning | colour |
|---|---|---|
| `host` | code on the Linux machine | blue |
| `device` | code on a microcontroller | circuit-board green |
| `wire` | links and messages | copper |
| `motionctx`, `irqctx`, `threadctx` | firmware execution contexts: motion interrupt, peripheral interrupts, thread mode | copper, blue, neutral |

To add a class: `KINDS` in `build.mjs` (the key's wording), `--<class>` and
`--<class>-bg` in `site.css`, and the list in `site.js` `mermaidConfig`.

Keep diagrams small: a few nodes, short labels, one idea each. A diagram
much wider than the text column is shown at its natural size and scrolls.

## Files

| file | role |
|---|---|
| `../build-html.sh` | entry command |
| `build.mjs` | the generator: Markdown to pages, link rewriting, templates, assets |
| `site.css` | the design: type, colour, layout, print |
| `site.js` | theme switch, diagram rendering, navigation |
| `screenshots.sh`, `screenshots.mjs` | the user guide's screenshots: the daemon and the print, and the browser that takes them |
| `gui-screenshots.sh` | the touchscreen interface's screenshots, from `ks-gui`'s preview |
| `same-pixels.py` | whether two PNG files have the same pixels (the screenshot script keeps a file that has) |
| `package.json`, `package-lock.json` | pinned dependencies |

## Type and licences

| use | face | licence |
|---|---|---|
| text and headings | Source Serif 4 | SIL Open Font License 1.1 |
| navigation, tables, diagrams | Atkinson Hyperlegible Next | SIL Open Font License 1.1 |
| code | Commit Mono | SIL Open Font License 1.1 |

The fonts come from the `@fontsource` packages. Their licence files, and
those of Mermaid (MIT) and highlight.js (BSD-3-Clause), are copied into
`_site/assets/licences/` with every build. markdown-it (MIT) is used at
build time only.

## Checking a change to the design

```sh
docs/build-html.sh
chromium --headless=new --window-size=1500,2600 --virtual-time-budget=9000 \
    --screenshot=/tmp/page.png "file://$PWD/docs/_site/dev/01-overview.html"
```

`--virtual-time-budget` gives the page time to render its diagrams. For the
dark theme, set `data-theme="dark"` on the `<html>` element of a copy of the
page.
