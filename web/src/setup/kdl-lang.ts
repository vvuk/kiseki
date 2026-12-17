// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// KDL highlighting for the raw view: a CodeMirror stream language that
// colours node names, property names, strings, numbers, keywords and
// comments. Only colour: the daemon parses the text.
import { StreamLanguage, type StreamParser } from '@codemirror/language';

interface State {
  /** Inside a `/* *\/` comment, its depth. */
  block: number;
  /** Inside a multi-line string: its closing delimiter. */
  multi: string | null;
  /** The next word is a node name. */
  head: boolean;
}

const WORD = /^[^\s\\/(){};[\]"#=]+/;

export const kdlParser: StreamParser<State> = {
  name: 'kdl',
  startState: () => ({ block: 0, multi: null, head: true }),
  copyState: (s) => ({ ...s }),
  token(stream, st) {
    if (stream.sol() && !st.multi && !st.block) st.head = true;
    if (st.multi) {
      const at = stream.string.indexOf(st.multi, stream.pos);
      if (at < 0) stream.skipToEnd();
      else {
        stream.pos = at + st.multi.length;
        st.multi = null;
      }
      return 'string';
    }
    if (st.block) {
      while (!stream.eol()) {
        if (stream.match('/*')) st.block++;
        else if (stream.match('*/')) {
          st.block--;
          if (!st.block) break;
        } else stream.next();
      }
      return 'blockComment';
    }
    if (stream.eatSpace()) return null;
    if (stream.match('//')) {
      stream.skipToEnd();
      return 'lineComment';
    }
    if (stream.match('/*')) {
      st.block = 1;
      return 'blockComment';
    }
    if (stream.match('/-')) return 'comment';
    const ch = stream.peek();
    if (ch === ';' || ch === '{' || ch === '}') {
      stream.next();
      st.head = true;
      return 'brace';
    }
    if (ch === '(') {
      stream.skipTo(')');
      stream.next();
      return 'typeName';
    }
    if (ch === '=') {
      stream.next();
      return 'operator';
    }
    const raw = stream.match(/^#+"(?:"")?/);
    if (raw) {
      const open = (raw as RegExpMatchArray)[0];
      const hashes = open.replace(/"/g, '');
      const close = (open.endsWith('"""') ? '"""' : '"') + hashes;
      const at = stream.string.indexOf(close, stream.pos);
      if (at < 0) {
        if (open.endsWith('"""')) st.multi = close;
        stream.skipToEnd();
      } else stream.pos = at + close.length;
      st.head = false;
      return 'string';
    }
    if (stream.match('"""')) {
      const at = stream.string.indexOf('"""', stream.pos);
      if (at < 0) {
        st.multi = '"""';
        stream.skipToEnd();
      } else stream.pos = at + 3;
      st.head = false;
      return 'string';
    }
    if (ch === '"') {
      stream.next();
      let esc = false;
      while (!stream.eol()) {
        const c = stream.next();
        if (esc) esc = false;
        else if (c === '\\') esc = true;
        else if (c === '"') break;
      }
      const wasHead = st.head;
      st.head = false;
      if (stream.peek() === '=') return 'propertyName';
      return wasHead ? 'tagName' : 'string';
    }
    if (stream.match(/^#[a-z-]+/)) {
      st.head = false;
      return 'keyword';
    }
    if (stream.match(/^[+-]?[0-9][0-9_]*(\.[0-9_]+)?([eE][+-]?[0-9]+)?/) || stream.match(/^[+-]?0[xob][0-9a-fA-F_]+/)) {
      st.head = false;
      return 'number';
    }
    if (stream.match(WORD)) {
      const wasHead = st.head;
      st.head = false;
      if (stream.peek() === '=') return 'propertyName';
      return wasHead ? 'tagName' : 'string';
    }
    stream.next();
    return null;
  },
  languageData: { commentTokens: { line: '//', block: { open: '/*', close: '*/' } } },
};

export const kdl = StreamLanguage.define(kdlParser);
