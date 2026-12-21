// Fingers on a page that has nothing else to point with, as a phone's does: touches sent through
// Chromium's own input (`Input.dispatchTouchEvent`), which the page gets as a screen's, the
// pointer events, gestures, and presses the browser makes of them included.

import assert from "node:assert/strict";
import { setTimeout } from "node:timers/promises";

/** What a phone's page is opened with, held upright and lying on its side. */
export const PHONE = {
  viewport: { width: 390, height: 844 },
  hasTouch: true,
  isMobile: true,
};
export const PHONE_SIDEWAYS = { ...PHONE, viewport: { width: 844, height: 390 } };

/** Between two moves of a finger, about as often as a phone's screen reports them. */
const MOVE_MS = 16;

/** How long a finger held still takes to count as held, and some to spare. */
const HELD_MS = 800;

/** How long a finger keeps still for what it moved to have come to rest under it. */
const RESTS_MS = 150;

/** One finger, the first on the screen, which the rest of the hand may join by number. */
export class Finger {
  /** Where each finger on the screen is, by its number. */
  #down = new Map();

  static async on(app) {
    return new Finger(app, await app.context.newCDPSession(app.page));
  }

  constructor(app, session) {
    Object.assign(this, { app, session });
  }

  #send(type) {
    const touchPoints = [...this.#down].map(([id, { x, y }]) => ({ x, y, id }));
    return this.session.send("Input.dispatchTouchEvent", { type, touchPoints });
  }

  /** Waits on this side's clock, which a busy page does not hold up. */
  wait(ms) {
    return setTimeout(ms);
  }

  async down({ x, y }, finger = 0) {
    this.#down.set(finger, { x, y });
    await this.#send("touchStart");
  }

  /** Lifts `finger`, or every one. */
  async up(finger) {
    if (finger === undefined) {
      this.#down.clear();
    } else {
      this.#down.delete(finger);
    }
    await this.#send("touchEnd");
  }

  /** Moves fingers in one step, each to where `points` has it by its number, and leaves the ones
   *  `points` has nowhere where they are. */
  async place(...points) {
    for (const [finger, point] of points.entries()) {
      if (point !== undefined) {
        assert.ok(this.#down.has(finger), `finger ${finger} is not on the screen to be moved`);
        this.#down.set(finger, point);
      }
    }
    await this.#send("touchMove");
  }

  /** Moves the first finger to `to` over `ms`, and with the last move does `last`. The page's
   *  answers are waited for only at the end: a finger does not stop for a page that is busy
   *  drawing. */
  async move(to, ms = 200, last = () => undefined) {
    const from = this.#down.get(0);
    const steps = Math.max(1, Math.round(ms / MOVE_MS));
    const sent = [];
    for (let step = 1; step <= steps; step += 1) {
      await this.wait(MOVE_MS);
      const part = step / steps;
      sent.push(
        this.place({ x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part }),
      );
    }
    sent.push(last());
    await Promise.all(sent);
  }

  /** Moves to `to` over `ms` and lifts while still moving: the last move and the lift are sent
   *  together, since a lift that a busy machine sends late is that of a finger at rest. */
  async flick(to, ms) {
    await this.move(to, ms, () => this.up());
  }

  /** Keeps still until what is under the finger has come to rest, and lifts. */
  async let_go() {
    await this.wait(RESTS_MS);
    await this.place();
    await this.up();
  }

  /** Puts the finger down at `from`, moves it to `to` over `ms`, and lets go of it at rest. */
  async drag(from, to, ms = 160) {
    await this.down(from);
    await this.move(to, ms);
    await this.let_go();
  }

  /** Puts the finger down at `from` and throws it to `to`. */
  async throw(from, to, ms = 96) {
    await this.down(from);
    await this.flick(to, ms);
  }

  async tap(at) {
    await this.down(at);
    await this.up();
  }

  /** Puts the finger down at `at` and keeps it there until it counts as held. */
  async hold(at) {
    await this.down(at);
    await this.wait(HELD_MS);
  }

  /** Where the middle of what is named `name` is, once it has stopped moving. */
  async resting(name, role) {
    let last;
    await this.app.until(async () => {
      const now = (await this.app.tree()).all(name, role)[0]?.middle;
      const still = last !== undefined && now?.x === last.x && now.y === last.y;
      last = now;
      return still;
    }, `${name} to come to rest`);
    return last;
  }

  /** Taps the middle of what is named `name`. */
  async press(name, role) {
    await this.app.able(name, role);
    await this.tap(await this.resting(name, role));
  }
}
