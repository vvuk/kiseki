// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The emergency stop's press rule (stop-press.ts) for every pointer
// sequence: a touch or pen press acts on its own pointerup within SLOP_PX
// of the stop (its rectangle at the down or at the up), the one click
// that may follow is swallowed, a mouse and the keyboard keep the click,
// a cancel, a lift farther away or an up without a down on the stop sends
// nothing, several contacts on the stop are one press, and each press is
// its own request.
import { describe, expect, it } from 'vitest';
import { SLOP_PX, StopPress, SWALLOW_MS, stopPress, type RectLike } from './stop-press';

/** The stop: 100 px wide, 44 px tall. */
const R: RectLike = { left: 100, right: 200, top: 100, bottom: 144 };
const CX = 150;
const CY = 122;

function rule() {
  let t = 1000;
  let sent = 0;
  const p = new StopPress(
    () => sent++,
    () => t,
  );
  return {
    p,
    sent: () => sent,
    later: (ms: number) => (t += ms),
  };
}
const touch = (id = 1, x = CX, y = CY) => ({
  pointerType: 'touch',
  pointerId: id,
  clientX: x,
  clientY: y,
});
const pen = (id = 2, x = CX, y = CY) => ({
  pointerType: 'pen',
  pointerId: id,
  clientX: x,
  clientY: y,
});
const mouse = { pointerType: 'mouse', pointerId: 1, clientX: CX, clientY: CY };
/** A tap: down at the centre, up at (x, y). */
function tap(r: ReturnType<typeof rule>, x = CX, y = CY, id = 1) {
  r.p.down(touch(id), R);
  return r.p.up(touch(id, x, y), R);
}

describe('StopPress', () => {
  it('a touch press down and up on the stop sends once, on the pointerup', () => {
    const r = rule();
    r.p.down(touch(), R);
    expect(r.sent()).toBe(0);
    expect(r.p.up(touch(), R)).toBe(true);
    expect(r.sent()).toBe(1);
  });

  it('the click that follows the same press is swallowed: one estop per tap', () => {
    const r = rule();
    tap(r);
    r.later(10);
    expect(r.p.click({ detail: 1, pointerType: 'touch' })).toBe(false);
    expect(r.sent()).toBe(1);
  });

  it('only ONE click is swallowed after a touch press: the next one sends', () => {
    const r = rule();
    tap(r);
    r.later(10);
    expect(r.p.click({ detail: 1, pointerType: 'touch' })).toBe(false);
    r.later(10);
    expect(r.p.click({ detail: 1, pointerType: 'touch' })).toBe(true);
    expect(r.p.click({ detail: 1 })).toBe(true);
    expect(r.sent()).toBe(3);
  });

  it('a click without pointerType (Safari) after a touch press is swallowed too', () => {
    const r = rule();
    tap(r);
    expect(r.p.click({ detail: 1 })).toBe(false);
    expect(r.sent()).toBe(1);
  });

  it('a mouse pointerdown after a touch press closes the swallow window (Safari mouse click)', () => {
    const r = rule();
    tap(r);
    r.later(100);
    r.p.down(mouse, R);
    expect(r.p.click({ detail: 1 })).toBe(true);
    expect(r.sent()).toBe(2);
  });

  it('a tap the browser spent on a fling (no click) sent on its pointerup', () => {
    const r = rule();
    tap(r, CX, CY, 7);
    expect(r.sent()).toBe(1);
    // No click comes; a later real click is its own press.
    r.later(SWALLOW_MS + 1);
    expect(r.p.click({ detail: 1, pointerType: 'touch' })).toBe(true);
    expect(r.sent()).toBe(2);
  });

  // Every side: just inside the slop sends, just past it does not.
  const sides: [string, number, number, number, number][] = [
    ['left', R.left - SLOP_PX, CY, R.left - SLOP_PX - 1, CY],
    ['right', R.right + SLOP_PX, CY, R.right + SLOP_PX + 1, CY],
    ['top', CX, R.top - SLOP_PX, CX, R.top - SLOP_PX - 1],
    ['bottom', CX, R.bottom + SLOP_PX, CX, R.bottom + SLOP_PX + 1],
    ['top-left corner', R.left - SLOP_PX, R.top - SLOP_PX, R.left - SLOP_PX - 1, R.top - SLOP_PX],
    ['bottom-right corner', R.right + SLOP_PX, R.bottom + SLOP_PX, R.right + SLOP_PX, R.bottom + SLOP_PX + 1],
  ];
  for (const [side, ix, iy, ox, oy] of sides) {
    it(`lifting ${SLOP_PX} px off the ${side} edge sends; 1 px farther sends nothing`, () => {
      const a = rule();
      expect(tap(a, ix, iy)).toBe(true);
      expect(a.sent()).toBe(1);
      const b = rule();
      expect(tap(b, ox, oy)).toBe(false);
      expect(b.sent()).toBe(0);
    });
  }

  it('lifting 3 px off the edge (a finger rolling as it lifts) sends', () => {
    const r = rule();
    expect(tap(r, R.left - 3, CY)).toBe(true);
  });

  it('down on the stop, up 40 px away: nothing (taking the press back)', () => {
    const r = rule();
    expect(tap(r, R.right + 40, CY)).toBe(false);
    expect(r.sent()).toBe(0);
  });

  it('the stop moved between down and up: an up near either rectangle sends', () => {
    // A banner pushed the stop down 60 px while the finger was on it.
    const moved: RectLike = { left: 100, right: 200, top: 160, bottom: 204 };
    const a = rule();
    a.p.down(touch(), R);
    expect(a.p.up(touch(1, CX, CY), moved)).toBe(true); // where it was
    const b = rule();
    b.p.down(touch(), R);
    expect(b.p.up(touch(1, CX, 200), moved)).toBe(true); // where it is
    const c = rule();
    c.p.down(touch(), R);
    expect(c.p.up(touch(1, CX, 260), moved)).toBe(false); // far from both
  });

  it('down outside, up on the stop (a finger sliding onto it): nothing', () => {
    const r = rule();
    expect(r.p.up(touch(), R)).toBe(false);
    expect(r.sent()).toBe(0);
  });

  it('a stale press does not survive: down, up far away, then an up on the stop with no down sends nothing', () => {
    const r = rule();
    r.p.down(pen(), R);
    expect(r.p.up(pen(2, 500, 500), R)).toBe(false);
    expect(r.p.up(pen(), R)).toBe(false);
    expect(r.sent()).toBe(0);
  });

  it('a finger resting on the stop (down, no up): nothing', () => {
    const r = rule();
    r.p.down(touch(), R);
    expect(r.sent()).toBe(0);
  });

  it('pointercancel sends nothing, and the up after it sends nothing either', () => {
    const r = rule();
    r.p.down(touch(), R);
    r.p.cancel(touch());
    expect(r.p.up(touch(), R)).toBe(false);
    expect(r.sent()).toBe(0);
  });

  it('a pen press acts like a touch press', () => {
    const r = rule();
    r.p.down(pen(), R);
    r.p.up(pen(), R);
    r.p.click({ detail: 1, pointerType: 'pen' });
    expect(r.sent()).toBe(1);
  });

  it('a mouse acts on the click only, once per click', () => {
    const r = rule();
    r.p.down(mouse, R);
    expect(r.p.up(mouse, R)).toBe(false);
    expect(r.sent()).toBe(0);
    expect(r.p.click({ detail: 1, pointerType: 'mouse' })).toBe(true);
    expect(r.sent()).toBe(1);
  });

  it('a mouse click right after a touch tap is not swallowed', () => {
    const r = rule();
    tap(r);
    expect(r.p.click({ detail: 1, pointerType: 'mouse' })).toBe(true);
    expect(r.sent()).toBe(2);
  });

  it('a click alone (keyboard: detail 0) sends, also right after a touch tap', () => {
    const r = rule();
    expect(r.p.click({ detail: 0 })).toBe(true);
    tap(r);
    expect(r.p.click({ detail: 0, pointerType: '' })).toBe(true);
    expect(r.sent()).toBe(3);
  });

  it('two fast taps send two (each press is its own request), each click swallowed', () => {
    const r = rule();
    for (let i = 0; i < 2; i++) {
      tap(r, CX, CY, 10 + i);
      r.later(5);
      r.p.click({ detail: 1, pointerType: 'touch' });
      r.later(60);
    }
    expect(r.sent()).toBe(2);
  });

  describe('several contacts on the stop are one press', () => {
    it('two fingers; the second slides off and lifts far, the first lifts on the stop: one', () => {
      const r = rule();
      r.p.down(touch(1), R);
      r.p.down(touch(2), R);
      expect(r.p.up(touch(2, CX, 400), R)).toBe(false);
      expect(r.p.up(touch(1), R)).toBe(true);
      expect(r.sent()).toBe(1);
    });

    it('two fingers both lifting on the stop: exactly one', () => {
      const r = rule();
      r.p.down(touch(1), R);
      r.p.down(touch(2), R);
      expect(r.p.up(touch(1), R)).toBe(true);
      expect(r.p.up(touch(2), R)).toBe(false);
      expect(r.sent()).toBe(1);
    });

    it('a tap while a palm rests on the stop sends at the tap; the palm sends nothing more, also sliding off', () => {
      for (const palmAt of [CY, 400]) {
        const r = rule();
        r.p.down(touch(1), R);
        r.p.down(touch(2, CX + 8), R);
        expect(r.p.up(touch(1), R)).toBe(true);
        expect(r.p.up(touch(2, CX + 8, palmAt), R)).toBe(false);
        expect(r.sent()).toBe(1);
      }
    });

    it('a palm that lands, then the finger slides off and the palm lifts on the stop: one', () => {
      const r = rule();
      r.p.down(touch(1), R);
      r.p.down(touch(2), R);
      expect(r.p.up(touch(1, CX, 400), R)).toBe(false);
      expect(r.p.up(touch(2), R)).toBe(true);
      expect(r.sent()).toBe(1);
    });

    it('all contacts lifting far away: nothing', () => {
      const r = rule();
      r.p.down(touch(1), R);
      r.p.down(touch(2), R);
      r.p.up(touch(1, 500, 500), R);
      r.p.up(touch(2, 500, 500), R);
      expect(r.sent()).toBe(0);
    });

    it('a contact going down after the send is a new press', () => {
      const r = rule();
      r.p.down(touch(1), R);
      r.p.down(touch(2), R);
      r.p.up(touch(1), R); // sends; 2 is spent
      r.p.down(touch(3), R);
      expect(r.p.up(touch(3), R)).toBe(true);
      expect(r.p.up(touch(2), R)).toBe(false);
      expect(r.sent()).toBe(2);
    });
  });
});

describe('stopPress action', () => {
  function button() {
    const b = document.createElement('button');
    document.body.append(b);
    let rect: RectLike = R;
    b.getBoundingClientRect = () => ({
      ...rect,
      x: rect.left,
      y: rect.top,
      width: rect.right - rect.left,
      height: rect.bottom - rect.top,
      toJSON: () => ({}),
    });
    let sent = 0;
    const a = stopPress(b, () => sent++);
    const ptr = (
      type: string,
      x: number,
      o: {
        pointerType?: string;
        id?: number;
        y?: number;
        at?: EventTarget;
      } = {},
    ) =>
      (o.at ?? b).dispatchEvent(
        Object.assign(new Event(type, { bubbles: true }), {
          pointerType: o.pointerType ?? 'touch',
          pointerId: o.id ?? 3,
          clientX: x,
          clientY: o.y ?? CY,
        }),
      );
    const click = (detail: number, pointerType?: string) => b.dispatchEvent(Object.assign(new MouseEvent('click', { bubbles: true, detail }), pointerType === undefined ? {} : { pointerType }));
    return {
      b,
      a,
      ptr,
      click,
      sent: () => sent,
      move: (r: RectLike) => (rect = r),
      done: () => {
        a.destroy();
        b.remove();
      },
    };
  }

  it('sends on a touch pointerup inside, swallows the click after it', () => {
    const t = button();
    t.ptr('pointerdown', CX);
    t.ptr('pointerup', CX);
    expect(t.sent()).toBe(1);
    t.click(1, 'touch');
    expect(t.sent()).toBe(1);
    t.done();
  });

  it('a tap lifting 3 px off the left edge sends (the fling tap that rolls off)', () => {
    const t = button();
    t.ptr('pointerdown', R.left + 2);
    t.ptr('pointerup', R.left - 3, { at: document.body });
    expect(t.sent()).toBe(1);
    t.done();
  });

  it('a lift 40 px away sends nothing (a captured touch may come up elsewhere)', () => {
    const t = button();
    t.ptr('pointerdown', CX);
    t.ptr('pointerup', R.right + 40);
    expect(t.sent()).toBe(0);
    t.done();
  });

  it('the stop moved under the finger (a banner above it): the up near where it was sends', () => {
    const t = button();
    t.ptr('pointerdown', CX);
    t.move({ left: 100, right: 200, top: 190, bottom: 234 });
    t.ptr('pointerup', CX, { at: document.body });
    expect(t.sent()).toBe(1);
    t.done();
  });

  it('a pen up delivered off the stop clears the press: a later stroke that lifts on the stop sends nothing', () => {
    const t = button();
    // (a) down on the stop, lifted 360 px away; the up goes to the page.
    t.ptr('pointerdown', CX, { pointerType: 'pen', id: 2 });
    t.ptr('pointerup', CX - 200, {
      pointerType: 'pen',
      id: 2,
      y: CY + 300,
      at: document.body,
    });
    // (b) down on the page, slid onto the stop, lifted there.
    t.ptr('pointerdown', CX - 200, {
      pointerType: 'pen',
      id: 2,
      y: CY + 300,
      at: document.body,
    });
    t.ptr('pointerup', CX, { pointerType: 'pen', id: 2 });
    expect(t.sent()).toBe(0);
    t.done();
  });

  it('an up on the stop with no down on it sends nothing, also after a lost up', () => {
    const t = button();
    t.ptr('pointerup', CX, { pointerType: 'pen', id: 2 });
    // A down on the stop whose up the page never saw, then a new down
    // of that pen on the page that lifts on the stop.
    t.ptr('pointerdown', CX, { pointerType: 'pen', id: 2 });
    t.ptr('pointerdown', CX - 200, {
      pointerType: 'pen',
      id: 2,
      at: document.body,
    });
    t.ptr('pointerup', CX, { pointerType: 'pen', id: 2 });
    expect(t.sent()).toBe(0);
    t.done();
  });

  it('two fingers on the stop: one estop whichever lifts on it first; all lifting far: none', () => {
    const t = button();
    t.ptr('pointerdown', CX, { id: 1 });
    t.ptr('pointerdown', CX + 8, { id: 2 });
    t.ptr('pointerup', CX, { id: 2, y: 400, at: document.body });
    t.ptr('pointerup', CX, { id: 1 });
    expect(t.sent()).toBe(1);
    t.ptr('pointerdown', CX, { id: 4 });
    t.ptr('pointerdown', CX + 8, { id: 5 });
    t.ptr('pointerup', CX, { id: 4 });
    t.ptr('pointerup', CX + 8, { id: 5 });
    expect(t.sent()).toBe(2);
    t.ptr('pointerdown', CX, { id: 6 });
    t.ptr('pointerdown', CX + 8, { id: 7 });
    t.ptr('pointerup', 600, { id: 6, at: document.body });
    t.ptr('pointerup', 600, { id: 7, at: document.body });
    expect(t.sent()).toBe(2);
    t.done();
  });

  it('pointercancel (anywhere): nothing', () => {
    const t = button();
    t.ptr('pointerdown', CX);
    t.ptr('pointercancel', CX, { at: document.body });
    t.ptr('pointerup', CX);
    expect(t.sent()).toBe(0);
    t.done();
  });

  it('a disabled stop sends nothing on any path', () => {
    const t = button();
    t.b.disabled = true;
    t.ptr('pointerdown', CX);
    t.ptr('pointerup', CX);
    t.click(0);
    expect(t.sent()).toBe(0);
    t.done();
  });

  it('keyboard and mouse clicks send once each; a held key does not repeat', () => {
    const t = button();
    t.click(0);
    t.click(1, 'mouse');
    expect(t.sent()).toBe(2);
    const held = new KeyboardEvent('keydown', {
      key: 'Enter',
      repeat: true,
      cancelable: true,
    });
    t.b.dispatchEvent(held);
    expect(held.defaultPrevented).toBe(true);
    const first = new KeyboardEvent('keydown', {
      key: 'Enter',
      repeat: false,
      cancelable: true,
    });
    t.b.dispatchEvent(first);
    expect(first.defaultPrevented).toBe(false);
    t.done();
  });

  it('destroy removes every listener, the window ones too', () => {
    const t = button();
    t.ptr('pointerdown', CX);
    t.a.destroy();
    t.ptr('pointerup', CX);
    t.click(0);
    t.ptr('pointerdown', CX);
    t.ptr('pointerup', CX);
    expect(t.sent()).toBe(0);
    t.b.remove();
  });
});
