// Fingers on the app's page, as a phone's browser hears them: touches sent through Chromium's own
// input (`Input.dispatchTouchEvent`), which the page gets as real ones, its pointer events and
// what it refuses of them included.

import { setTimeout } from "node:timers/promises";

/** A phone held upright, and lying on its side: one finger for a pointer, and a narrow window. */
export const PHONE = {
  viewport: { width: 390, height: 844 },
  hasTouch: true,
  isMobile: true,
};
export const PHONE_SIDEWAYS = { ...PHONE, viewport: { width: 844, height: 390 } };

/** Between two moves of a finger, as often as a phone's screen reports them. */
const MOVE_MS = 16;

/** The hand over one page. */
export class Hand {
  /** Where each finger on the screen is, by its number. */
  #down = new Map();

  static async over(app) {
    return new Hand(app, await app.context.newCDPSession(app.page));
  }

  constructor(app, session) {
    Object.assign(this, { app, session });
  }

  #send(type) {
    const touchPoints = [...this.#down].map(([id, { x, y }]) => ({ x, y, id }));
    return this.session.send("Input.dispatchTouchEvent", { type, touchPoints });
  }

  /** Puts `finger` down at a point. */
  async down({ x, y }, finger = 0) {
    this.#down.set(finger, { x, y });
    await this.#send("touchStart");
  }

  /** Moves fingers at once, each to where `points` has it. */
  async move(...points) {
    points.forEach((point, finger) => this.#down.set(finger, point));
    await this.#send("touchMove");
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

  /** Waits on this side's clock, which a busy page does not hold up. */
  wait(ms) {
    return setTimeout(ms);
  }

  async tap(point) {
    await this.down(point);
    await this.up();
  }

  /** Taps the middle of what is named `name`. */
  async tap_on(name, role) {
    await this.app.find(name, role);
    await this.tap((await this.app.find(name, role)).middle);
  }

  /** Moves the finger that is down from `from` to `to` in `steps`, one every `MOVE_MS`, and then
   *  does `last`. The page's answers are waited for only at the end: a finger does not stop for a
   *  page that is busy drawing. */
  async travel(from, to, steps = 10, last = () => undefined) {
    const sent = [];
    for (let step = 1; step <= steps; step += 1) {
      const share = step / steps;
      sent.push(
        this.move({ x: from.x + (to.x - from.x) * share, y: from.y + (to.y - from.y) * share }),
      );
      await this.wait(MOVE_MS);
    }
    sent.push(last());
    await Promise.all(sent);
  }

  /** Drags from `from` to `to`, and lifts the finger while it still moves, or, with `rests`, once
   *  it has come to rest. */
  async drag(from, to, { steps, rests = false } = {}) {
    await this.down(from);
    if (!rests) {
      await this.travel(from, to, steps, () => this.up());
      return;
    }
    await this.travel(from, to, steps);
    await this.wait(150);
    await this.move(to);
    await this.wait(50);
    await this.up();
  }
}
