import { describe, expect, test } from "vitest";
import vectors from "../../../../../../spec/touch_vectors.json";
import { swipeOutcome } from "./gallerySwipe";
import { coasted, doubleTapped, held, moved, rested, type View } from "./galleryZoom";
import { VelocityTracker, coast, rubberBand, shown } from "./scrollPhysics";

function expectView(view: View, expected: View) {
  expect(view.scale).toBeCloseTo(expected.scale, 8);
  expect(view.x).toBeCloseTo(expected.x, 8);
  expect(view.y).toBeCloseTo(expected.y, 8);
}

describe("spec/touch_vectors.json", () => {
  test.each(vectors.rubberBand)("a pull of $beyond past an end of $room", (pull) => {
    expect(rubberBand(pull.beyond, pull.room)).toBeCloseTo(pull.shown, 8);
  });

  test.each(vectors.shown)("a thing dragged to $at", (drag) => {
    expect(shown(drag.at, drag.range, drag.room)).toBeCloseTo(drag.shown, 8);
  });

  test.each(vectors.coast)("a thing thrown at $velocity, $elapsedMs ms on", (thrown) => {
    const now = coast(thrown.velocity, thrown.elapsedMs);
    expect(now.velocity).toBeCloseTo(thrown.kept, 8);
    expect(now.travelled).toBeCloseTo(thrown.travelled, 8);
  });

  test.each(vectors.velocity)("a finger lifted at $at", ({ samples, at, velocity }) => {
    const tracker = new VelocityTracker();
    for (const [position = 0, sampled = 0] of samples) {
      tracker.add(position, sampled);
    }
    expect(tracker.velocity(at)).toBeCloseTo(velocity, 8);
  });

  test.each(vectors.swipe)("a swipe of $travel lifted at $velocity", (swipe) => {
    expect(swipeOutcome(swipe.travel, swipe.velocity, swipe.width, swipe)).toBe(swipe.outcome);
  });

  test.each(vectors.zoom)("fingers from $was to $now", (zoom) => {
    const about = zoom.now.centre;
    const asked = moved(zoom.from, zoom.was, zoom.now);
    expectView(asked, zoom.asked);
    const { view, beyond } = held(asked, about, zoom.frame, zoom.carry);
    expectView(view, zoom.held);
    expect(beyond).toBeCloseTo(zoom.beyond, 8);
    const rest = rested(asked, about, zoom.frame);
    expectView(rest, zoom.rested);
    expectView(doubleTapped(zoom.from, about, zoom.frame), zoom.doubleTapped);
    const thrown = coasted(rest, zoom.thrown, zoom.elapsedMs, zoom.frame);
    expectView(thrown.view, zoom.coasted);
    expect(thrown.velocity.x).toBeCloseTo(zoom.speed.x, 8);
    expect(thrown.velocity.y).toBeCloseTo(zoom.speed.y, 8);
  });
});
