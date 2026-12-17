// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A line comparison for the conflict view: each line of both texts,
// marked when it is not part of their longest common run of lines. Texts
// over `MAX_LINES` lines are compared by line content alone.

export const MAX_LINES = 4000;

export interface Line {
  text: string;
  only: boolean;
}

export function lineDiff(a: string, b: string): { a: Line[]; b: Line[] } {
  const la = a.split('\n');
  const lb = b.split('\n');
  if (la.length * lb.length > MAX_LINES * MAX_LINES / 4) {
    const sa = new Set(la);
    const sb = new Set(lb);
    return { a: la.map((t) => ({ text: t, only: !sb.has(t) })), b: lb.map((t) => ({ text: t, only: !sa.has(t) })) };
  }
  // Longest common subsequence of lines.
  const n = la.length;
  const m = lb.length;
  const w = m + 1;
  const dp = new Uint32Array((n + 1) * w);
  for (let i = n - 1; i >= 0; i--)
    for (let j = m - 1; j >= 0; j--) dp[i * w + j] = la[i] === lb[j] ? dp[(i + 1) * w + j + 1] + 1 : Math.max(dp[(i + 1) * w + j], dp[i * w + j + 1]);
  const ka = new Array<boolean>(n).fill(true);
  const kb = new Array<boolean>(m).fill(true);
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (la[i] === lb[j]) {
      ka[i++] = false;
      kb[j++] = false;
    } else if (dp[(i + 1) * w + j] >= dp[i * w + j + 1]) i++;
    else j++;
  }
  return { a: la.map((t, k) => ({ text: t, only: ka[k] })), b: lb.map((t, k) => ({ text: t, only: kb[k] })) };
}
