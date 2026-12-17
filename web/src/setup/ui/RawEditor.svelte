<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The raw KDL of the draft (CodeMirror 6): line numbers, KDL colours,
     the diagnostics as gutter marks and underlines. Typing sets the
     draft's text; a text set from outside (a form edit, revert) replaces
     only the part that changed, so the cursor stays. Tab is left to the
     page's focus order (Escape then Tab leaves the editor too). -->
<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { EditorState, Compartment } from '@codemirror/state';
  import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection } from '@codemirror/view';
  import { defaultKeymap, history, historyKeymap } from '@codemirror/commands';
  import { HighlightStyle, syntaxHighlighting, bracketMatching } from '@codemirror/language';
  import { lintGutter, setDiagnostics, type Diagnostic as CmDiagnostic } from '@codemirror/lint';
  import { tags as t } from '@lezer/highlight';
  import { kdl } from '../kdl-lang';
  import { Offsets } from '../text';
  import type { Diagnostic } from '../types';

  let {
    text,
    diagnostics,
    file,
    readOnly = false,
    onchange,
    reveal = null,
    show = null,
    label = 'Raw KDL',
  }: {
    text: string;
    diagnostics: Diagnostic[];
    file: string;
    readOnly?: boolean;
    onchange: (t: string) => void;
    /** Put the cursor here and scroll to it (a new object each time). */
    reveal?: { line: number; col: number } | null;
    /** Scroll this string index into view and mark its line, without
     *  taking the focus (the node picked in the tree). */
    show?: { index: number } | null;
    label?: string;
  } = $props();

  let host: HTMLDivElement;
  let view: EditorView | null = null;
  const ro = new Compartment();
  let applying = false;

  const style = HighlightStyle.define([
    { tag: t.tagName, color: 'var(--accent-text)', fontWeight: '600' },
    { tag: t.propertyName, color: 'var(--text-2)' },
    { tag: t.string, color: 'color-mix(in srgb, var(--ok) var(--tone-ink), var(--text))' },
    { tag: t.number, color: 'color-mix(in srgb, var(--warn) var(--tone-ink), var(--text))' },
    { tag: t.keyword, color: 'color-mix(in srgb, var(--warn) var(--tone-ink), var(--text))' },
    { tag: [t.lineComment, t.blockComment, t.comment], color: 'var(--text-3)', fontStyle: 'italic' },
    { tag: t.typeName, color: 'var(--text-3)' },
  ]);

  const theme = EditorView.theme({
    '&': { backgroundColor: 'var(--surface)', color: 'var(--text)', fontSize: '12.5px', height: '100%' },
    '.cm-content': { fontFamily: 'var(--mono)', caretColor: 'var(--text)' },
    '.cm-scroller': { fontFamily: 'var(--mono)', lineHeight: '1.6' },
    '.cm-gutters': { backgroundColor: 'var(--surface-2)', color: 'var(--text-3)', border: 'none', borderRight: '1px solid var(--border)' },
    '.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--accent-soft) 55%, transparent)' },
    '.cm-activeLineGutter': { backgroundColor: 'var(--accent-soft)', color: 'var(--accent-text)' },
    '&.cm-focused': { outline: '2px solid var(--accent)', outlineOffset: '-2px' },
    '.cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection': { backgroundColor: 'color-mix(in srgb, var(--accent) 30%, transparent) !important' },
    '.cm-cursor': { borderLeftColor: 'var(--text)' },
    '.cm-lintRange-error': { backgroundImage: 'none', textDecoration: 'underline wavy var(--fault)', textUnderlineOffset: '3px' },
    '.cm-lintRange-warning': { backgroundImage: 'none', textDecoration: 'underline wavy var(--warn)', textUnderlineOffset: '3px' },
    '.cm-tooltip': { backgroundColor: 'var(--surface)', border: '1px solid var(--border)', color: 'var(--text)' },
    '.cm-diagnostic-error': { borderLeftColor: 'var(--fault)' },
    '.cm-diagnostic-warning': { borderLeftColor: 'var(--warn)' },
  });

  /** The diagnostics of this file as CodeMirror ranges: from the column to
   *  the end of the word there (the whole line without a column). */
  function cmDiagnostics(doc: string): CmDiagnostic[] {
    const o = new Offsets(doc);
    const out: CmDiagnostic[] = [];
    for (const d of diagnostics) {
      if (d.file !== file || d.line === null) continue;
      const lineStart = o.at(d.line, 1);
      const nl = doc.indexOf('\n', lineStart);
      const lineEnd = nl < 0 ? doc.length : nl;
      let from = d.col === null ? lineStart + (/^[ \t]*/.exec(doc.slice(lineStart))![0].length) : o.at(d.line, d.col);
      let to = d.col === null ? lineEnd : from + (/^[^\s;{}]*/.exec(doc.slice(from, lineEnd))![0].length);
      if (to <= from) to = Math.min(from + 1, doc.length);
      if (from >= doc.length) from = Math.max(0, doc.length - 1);
      out.push({ from, to: Math.max(to, from), severity: d.severity, message: d.message + (d.help ? `\nhelp: ${d.help}` : '') });
    }
    return out;
  }

  onMount(() => {
    view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers(),
          EditorView.lineWrapping,
          highlightActiveLineGutter(),
          history(),
          drawSelection(),
          bracketMatching(),
          highlightActiveLine(),
          kdl,
          syntaxHighlighting(style),
          lintGutter(),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          theme,
          ro.of([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]),
          EditorView.contentAttributes.of({ 'aria-label': label, 'data-testid': 'raw-editor' }),
          EditorView.updateListener.of((u) => {
            if (u.docChanged && !applying) onchange(u.state.doc.toString());
          }),
        ],
      }),
    });
    view.dispatch(setDiagnostics(view.state, cmDiagnostics(text)));
  });

  onDestroy(() => view?.destroy());

  // A text from outside: replace the changed middle only.
  $effect(() => {
    const next = text;
    if (!view) return;
    const cur = view.state.doc.toString();
    if (cur === next) return;
    let a = 0;
    while (a < cur.length && a < next.length && cur[a] === next[a]) a++;
    let b = 0;
    while (b < cur.length - a && b < next.length - a && cur[cur.length - 1 - b] === next[next.length - 1 - b]) b++;
    applying = true;
    view.dispatch({ changes: { from: a, to: cur.length - b, insert: next.slice(a, next.length - b) } });
    applying = false;
  });

  $effect(() => {
    const d = diagnostics;
    void d;
    if (view) view.dispatch(setDiagnostics(view.state, cmDiagnostics(view.state.doc.toString())));
  });

  $effect(() => {
    const r = readOnly;
    view?.dispatch({ effects: ro.reconfigure([EditorState.readOnly.of(r), EditorView.editable.of(!r)]) });
  });

  $effect(() => {
    const s = show;
    if (!s || !view || view.hasFocus) return;
    const pos = Math.min(s.index, view.state.doc.length);
    view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: 'start', yMargin: 24 }) });
  });

  $effect(() => {
    const r = reveal;
    if (!r || !view) return;
    const o = new Offsets(view.state.doc.toString());
    const pos = o.at(r.line, r.col);
    view.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: 'center' }) });
    view.focus();
  });
</script>

<div class="raw" bind:this={host}></div>

<style>
  .raw {
    height: 100%;
    min-height: 240px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    overflow: hidden;
  }
  .raw :global(.cm-editor) {
    height: 100%;
  }
</style>
