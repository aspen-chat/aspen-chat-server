// How much of the screen around each control a finger may press to reach it, held to the smallest
// square a fingertip reliably hits, as the TypeScript client's phone specs hold its `tap-target`.

import { OPERATED } from "./audit.mjs";

/** The smallest square a fingertip reliably hits, in the page's own pixels. */
const TOUCH = 44;

/** How high a row of a list may be, as the TypeScript client's are. */
const ROW = 32;

/** How much of it a nearer neighbour may take, and what drawing on whole pixels does. */
const SHARED = 4;

/** What a control may be scrolled out of. */
const SCROLLED = new Set([
  "Grid",
  "List",
  "ListBox",
  "Log",
  "Main",
  "Navigation",
  "ScrollView",
  "Table",
  "TabList",
  "TabPanel",
]);

/** What is drawn over the rest of the page, which then answers nothing. */
const COVERING = new Set(["Dialog", "AlertDialog", "Menu"]);

/** What is one of a list, however many there are of it. */
const LISTED = new Set(["Tab", "CheckBox", "RadioButton", "MenuItem"]);

const FIELDS = new Set(["TextInput", "MultilineTextInput"]);

/** Right, left, down, and up. */
const RAYS = [
  [1, 0],
  [-1, 0],
  [0, 1],
  [0, -1],
];

/** How far from a control's middle is asked about: a control's area reaches half of `TOUCH`. */
const REACH = TOUCH / 2 + 1;

/** Where the control a press at each of `points` reaches is drawn, or nothing where it reaches
 *  none. */
export async function reached(app, points) {
  const flat = points.flatMap(({ x, y }) => [x, y]);
  const found = await app.page.evaluate(async (flat) => {
    const module = await import(new URL("/aspen_web.js", window.location.href).href);
    return [...module.controls_at(Float32Array.from(flat))];
  }, flat);
  return points.map((_, at) => {
    const [left, top, right, bottom] = found.slice(at * 4, at * 4 + 4);
    return Number.isNaN(left) ? undefined : { left, top, right, bottom };
  });
}

/** Whether two places are one, but for what drawing on whole pixels moves them by. */
function same(one, other) {
  return ["left", "top", "right", "bottom"].every((side) => Math.abs(one[side] - other[side]) < 1);
}

/** The controls wholly in view, on the screen and within everything they scroll in, each with the
 *  sides of what it is seen through: the screen, cut by everything it scrolls in. */
function in_view(app, nodes) {
  const { width, height } = app.page.viewportSize();
  const screen = sides({ x: 0, y: 0, width, height });
  const parents = new Map(nodes.flatMap((node) => node.children.map((child) => [child, node])));
  return nodes.flatMap((control) => {
    if (
      !OPERATED.has(control.role) ||
      control.aria.disabled === true ||
      control.bounds.width <= 1
    ) {
      return [];
    }
    const drawn = sides(control.bounds);
    let shown = screen;
    for (let around = parents.get(control.key); around; around = parents.get(around.key)) {
      if (SCROLLED.has(around.role)) {
        const scroller = sides(around.bounds);
        if (!holds(scroller, drawn)) {
          return [];
        }
        shown = {
          left: Math.max(shown.left, scroller.left),
          top: Math.max(shown.top, scroller.top),
          right: Math.min(shown.right, scroller.right),
          bottom: Math.min(shown.bottom, scroller.bottom),
        };
      }
    }
    return holds(screen, drawn) ? [{ control, shown }] : [];
  });
}

/**
 * Every control on the screen that answers a finger in less than it must, with how far it does:
 * `{ name, role, drawn, width, height }`. What is as wide as a fingertip needs, or stands against
 * the next, as a row of a list or a button in one does, may be as high as a row is.
 */
export async function small_controls(app) {
  const { nodes } = await app.tree();
  const controls = in_view(app, nodes);
  // Beneath a dialog or a menu nothing is pressed.
  const covered = nodes.some(({ role }) => COVERING.has(role));
  const answers = await reached(
    app,
    controls.map(({ control }) => control.middle),
  );
  const found = [];
  for (const [at, { control, shown }] of controls.entries()) {
    const { key, name, role, bounds } = control;
    const answer = answers[at];
    if (!answer) {
      if (!covered) {
        found.push({ name, role, drawn: bounds, width: 0, height: 0 });
      }
      continue;
    }
    // Something over it, or a row a finger presses instead of the handle a screen reader does. A
    // field answers over the whole of its frame, which is larger than the field is.
    const drawn = sides(bounds);
    const another = nodes.some(
      (other) =>
        OPERATED.has(other.role) &&
        other.key !== key &&
        (same(sides(other.bounds), answer) ||
          (FIELDS.has(other.role) && holds(answer, sides(other.bounds)))),
    );
    if (!same(answer, drawn) && (another || !(holds(drawn, answer) || holds(answer, drawn)))) {
      continue;
    }
    // A pixel at a time from the middle each way, until a press reaches something else.
    const middle = {
      x: (answer.left + answer.right) / 2,
      y: (answer.top + answer.bottom) / 2,
    };
    const points = RAYS.flatMap(([across, down]) =>
      Array.from({ length: REACH }, (_, step) => ({
        x: middle.x + across * (step + 0.5),
        y: middle.y + down * (step + 0.5),
      })),
    );
    const along = await reached(app, points);
    const { width, height } = app.page.viewportSize();
    const stops = RAYS.map((_, ray) => {
      const others = along.slice(ray * REACH, (ray + 1) * REACH);
      const stop = others.findIndex((other, step) => {
        const { x, y } = points[ray * REACH + step];
        // A finger at the screen's edge reaches what is there as well as one further in does, and
        // one past the end of what it scrolls in reaches it once it is scrolled further in.
        const on_screen = x >= 0 && y >= 0 && x < width && y < height;
        const past_its_scroller =
          !other && (x < shown.left || y < shown.top || x >= shown.right || y >= shown.bottom);
        if (past_its_scroller) {
          return false;
        }
        // A field's frame takes the caret to the field.
        const its = other && (same(other, answer) || (FIELDS.has(role) && holds(other, answer)));
        return on_screen && !its;
      });
      return stop === -1 ? { far: REACH } : { far: stop, by: others[stop] };
    });
    // Cut off where what it scrolls in ends, and whole once it is scrolled to.
    const half = [
      (answer.right - answer.left) / 2,
      (answer.right - answer.left) / 2,
      (answer.bottom - answer.top) / 2,
      (answer.bottom - answer.top) / 2,
    ];
    if (stops.some(({ far, by }, ray) => far < REACH && !by && far < half[ray] - 1)) {
      continue;
    }
    const [end, start, below, above] = stops;
    const across = end.far + start.far;
    const down = below.far + above.far;
    if (
      across < TOUCH - SHARED ||
      down <
        (LISTED.has(role) || below.by || above.by || bounds.width >= TOUCH ? ROW : TOUCH - SHARED)
    ) {
      found.push({ name, role, drawn: bounds, width: across, height: down });
    }
  }
  return found;
}

function sides({ x, y, width, height }) {
  return { left: x, top: y, right: x + width, bottom: y + height };
}

/** Whether `inner` is within `outer`, or they are one. */
function holds(outer, inner) {
  return (
    outer.left <= inner.left + 1 &&
    outer.top <= inner.top + 1 &&
    outer.right >= inner.right - 1 &&
    outer.bottom >= inner.bottom - 1
  );
}
