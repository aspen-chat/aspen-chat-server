// Every screen of the app on a phone held either way, beneath a notch: each control answers a
// finger as widely as it must, and nothing a person reads or presses is under what the system
// draws over the screen's edges or runs off its sides.

import assert from "node:assert/strict";
import { screens } from "../phone_screens.mjs";
import { small_controls } from "../touch_areas.mjs";
import { beneath_the_edges } from "../insets.mjs";

/** A phone with a notch, held upright and on its side. */
const HELD = {
  upright: {
    viewport: { width: 390, height: 844 },
    insets: { top: 59, right: 0, bottom: 34, left: 0 },
  },
  sideways: {
    viewport: { width: 844, height: 390 },
    insets: { top: 0, right: 59, bottom: 21, left: 59 },
  },
};

export default async function fitting({ signed_in, operator, name }) {
  const found = [];
  for (const [held, { viewport, insets }] of Object.entries(HELD)) {
    const open = async (path, context) => {
      const app = await signed_in(path, context);
      const session = await app.context.newCDPSession(app.page);
      await session.send("Emulation.setSafeAreaInsetsOverride", { insets });
      return app;
    };
    const opened = await screens(
      { signed_in: open, operator, name },
      async (app, what) => {
        await app.shot(`${held}-${what}`);
        const at = `${held} ${what}`;
        const round = ({ x, y, width, height }) => [x, y, width, height].map(Math.round).join(" ");
        for (const { role, name, drawn, width, height } of await small_controls(app)) {
          found.push(`${at}: ${role} ${name} (${round(drawn)}) answers ${width} by ${height}`);
        }
        for (const { role, name, bounds } of await beneath_the_edges(app, insets)) {
          found.push(`${at}: ${role} ${name} (${round(bounds)}) is beneath an edge`);
        }
      },
      { viewport },
    );
    for (const app of opened) {
      assert.deepEqual(app.errors, [], held);
    }
  }
  assert.deepEqual(found, []);
}
