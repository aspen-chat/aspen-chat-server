// A finger on a page that has nothing else to point with, as a phone's does: touches dispatched
// through DevTools, which Chromium makes pointer events, gestures, and presses of as it does a
// screen's.

/** What a phone's page is opened with. */
export const PHONE = {
  viewport: { width: 390, height: 844 },
  hasTouch: true,
  isMobile: true,
};

/** How long a finger held still takes to count as held, and some to spare. */
const HELD_MS = 800;

export class Finger {
  static async on(app) {
    return new Finger(app, await app.context.newCDPSession(app.page));
  }

  constructor(app, session) {
    Object.assign(this, { app, session });
  }

  async #send(type, points) {
    await this.session.send("Input.dispatchTouchEvent", { type, touchPoints: points });
  }

  async down({ x, y }) {
    this.at = { x, y };
    await this.#send("touchStart", [this.at]);
  }

  /** Moves to `to` in steps of about a frame each, over `ms`. */
  async move(to, ms = 200) {
    const from = this.at;
    const steps = Math.max(1, Math.round(ms / 16));
    for (let step = 1; step <= steps; step += 1) {
      const part = step / steps;
      this.at = { x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part };
      await this.#send("touchMove", [this.at]);
      await this.app.page.waitForTimeout(16);
    }
  }

  async up() {
    await this.#send("touchEnd", []);
  }

  async tap(at) {
    await this.down(at);
    await this.up();
  }

  /** Puts the finger down at `at` and keeps it there until it counts as held. */
  async hold(at) {
    await this.down(at);
    await this.app.page.waitForTimeout(HELD_MS);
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
    await this.tap(await this.resting(name, role));
  }
}
