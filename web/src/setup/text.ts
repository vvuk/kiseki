// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Positions in a draft: the daemon counts UTF-8 bytes (spans), lines and
// columns from 1 (diagnostics); the page's strings count UTF-16 units.

/** UTF-8 byte offset <-> string index for one text. */
export class Offsets {
  /** byte offset of each string index (length + 1 entries). */
  private bytes: Uint32Array;
  /** index of each line's first character (line 1 at [0]). */
  readonly lineStarts: number[];

  constructor(readonly text: string) {
    const n = text.length;
    this.bytes = new Uint32Array(n + 1);
    this.lineStarts = [0];
    let b = 0;
    for (let i = 0; i < n; i++) {
      this.bytes[i] = b;
      const c = text.charCodeAt(i);
      if (c < 0x80) b += 1;
      else if (c < 0x800) b += 2;
      else if (c >= 0xd800 && c <= 0xdbff && i + 1 < n) {
        // A surrogate pair: four bytes for the pair; its second half has
        // the first half's offset (no byte offset falls inside a pair).
        this.bytes[++i] = b;
        b += 4;
        continue;
      } else b += 3;
      if (c === 10) this.lineStarts.push(i + 1);
    }
    this.bytes[n] = b;
  }

  /** The string index of a byte offset (clamped to the text). */
  index(byte: number): number {
    const a = this.bytes;
    if (byte <= 0) return 0;
    if (byte >= a[a.length - 1]) return a.length - 1;
    let lo = 0;
    let hi = a.length - 1;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (a[mid] < byte) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  /** The byte offset of a string index. */
  byte(index: number): number {
    return this.bytes[Math.max(0, Math.min(index, this.bytes.length - 1))];
  }

  /** The 1-based line of a string index. */
  line(index: number): number {
    const s = this.lineStarts;
    let lo = 0;
    let hi = s.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (s[mid] <= index) lo = mid;
      else hi = mid - 1;
    }
    return lo + 1;
  }

  /** The string index of a 1-based line and column (the column counts
   *  characters, as the daemon's diagnostics do: a character outside the
   *  BMP is one column; clamped to the line). Null line: the start. */
  at(line: number | null, col: number | null): number {
    if (line === null) return 0;
    const l = Math.max(1, Math.min(line, this.lineStarts.length));
    const start = this.lineStarts[l - 1];
    const end = l < this.lineStarts.length ? this.lineStarts[l] - 1 : this.text.length;
    let i = start;
    for (let c = 1; c < (col ?? 1) && i < end; c++) {
      const u = this.text.charCodeAt(i);
      i += u >= 0xd800 && u <= 0xdbff && i + 1 < end ? 2 : 1;
    }
    return Math.min(i, end);
  }

  /** The 1-based column (in characters) of a string index. */
  col(index: number): number {
    const start = this.lineStarts[this.line(index) - 1];
    return [...this.text.slice(start, index)].length + 1;
  }

  /** The text of a byte span. */
  slice(span: { start: number; end: number }): string {
    return this.text.slice(this.index(span.start), this.index(span.end));
  }
}
