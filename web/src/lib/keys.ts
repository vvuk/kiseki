// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// When a page-wide key may act: the one rule of the monitor's keys and
// the shortcuts (`shell/shortcuts.ts`). Pure; imports nothing.

/** An overlay or a question: while one is open anywhere in the page, no
 *  monitor key acts (also when the focus has left it for the body). */
export const OVERLAY =
  '[role="menu"], [role="dialog"], [role="alertdialog"], [role="listbox"], [data-question]';

/** Whether a key press may act on the monitor (not typing, not pressing
 *  a button, no menu, dialog or question open, no modifier). */
export function keyIsFree(e: KeyboardEvent): boolean {
  if (e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return false;
  const t = e.target instanceof Element ? e.target : null;
  const doc = t?.ownerDocument ?? (typeof document === "undefined" ? null : document);
  if (doc?.querySelector(OVERLAY)) return false;
  if (t) {
    if (
      /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) ||
      (t as HTMLElement).isContentEditable
    )
      return false;
    if (t.closest(OVERLAY))
      return false;
    // On a button, space and Enter press it; the other keys still work.
    if (
      (t.tagName === "BUTTON" ||
        t.getAttribute("role") === "button" ||
        t.tagName === "A") &&
      (e.key === " " || e.key === "Enter")
    )
      return false;
  }
  return true;
}

