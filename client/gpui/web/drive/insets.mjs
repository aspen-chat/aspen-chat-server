// What the system draws over a phone's screen, a notch, rounded corners, and a home indicator, and
// what of the app is beneath it.

import { OPERATED } from "./audit.mjs";
import { reached } from "./touch_areas.mjs";

/** What is wider than its place scrolls in it sideways, as a table and a row of tabs do. */
const SIDEWAYS = new Set(["Navigation", "Table", "TabList"]);

/** How far apart the places asked about are, less than any control is across. */
const STEP = 12;

/** Every control a press within `insets` of the screen's edges reaches where it is drawn, and
 *  every control and piece of text that runs off the screen's sides and is not scrolled to there,
 *  as `{ name, role, bounds }`. */
export async function beneath_the_edges(app, insets) {
  const { width, height } = app.page.viewportSize();
  const along = (from, to) =>
    Array.from({ length: Math.ceil((to - from) / STEP) }, (_, at) => from + (at + 0.5) * STEP);
  const strips = [
    [0, 0, width, insets.top],
    [0, height - insets.bottom, width, height],
    [0, 0, insets.left, height],
    [width - insets.right, 0, width, height],
  ];
  const points = strips.flatMap(([left, top, right, bottom]) =>
    along(left, right).flatMap((x) => along(top, bottom).map((y) => ({ x, y }))),
  );
  const { nodes } = await app.tree();
  const within = ({ x, y }, { left, top, right, bottom }) =>
    x >= left && x < right && y >= top && y < bottom;
  const answers = await reached(app, points);
  const covered = new Map(
    answers
      .filter((drawn, at) => drawn && within(points[at], drawn))
      .map((drawn) => [JSON.stringify(drawn), drawn]),
  );
  const pressed = [...covered.values()].map(({ left, top, right, bottom }) => {
    const node = nodes.find(
      ({ role, bounds }) =>
        OPERATED.has(role) && Math.abs(bounds.x - left) < 1 && Math.abs(bounds.y - top) < 1,
    );
    const bounds = { x: left, y: top, width: right - left, height: bottom - top };
    return { name: node?.name, role: node?.role, bounds };
  });
  const scrolled = new Set();
  const under = new Map(nodes.map((node) => [node.key, node.children]));
  const scrolls = (key) => {
    scrolled.add(key);
    under.get(key)?.forEach(scrolls);
  };
  const on_screen = ({ bounds }) => bounds.x >= 0 && bounds.x + bounds.width <= width;
  for (const node of nodes) {
    // It scrolls in itself, or in what holds it.
    const around = nodes.find(({ children }) => children.includes(node.key));
    if (SIDEWAYS.has(node.role) && (on_screen(node) || (around && on_screen(around)))) {
      scrolls(node.key);
    }
  }
  const aside = nodes.filter(
    ({ key, role, bounds: { x, width: across } }) =>
      !scrolled.has(key) &&
      (OPERATED.has(role) || role === "Label") &&
      across > 1 &&
      (x < 0 || x + across > width) &&
      x < width &&
      x + across > 0,
  );
  return [...pressed, ...aside.map(({ name, role, bounds }) => ({ name, role, bounds }))];
}
