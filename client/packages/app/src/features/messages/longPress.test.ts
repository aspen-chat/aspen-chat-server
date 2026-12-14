import { describe, expect, it } from "vitest";
import { ignoreLift } from "./longPress";

/** Raises `type` at `target` with no fingers left on it, answering whether it was cancelled. */
function raise(target: EventTarget, type: string): boolean {
  const event = new TouchEvent(type, { cancelable: true, touches: [] });
  target.dispatchEvent(event);
  return event.defaultPrevented;
}

describe("ignoreLift", () => {
  it("cancels the lift of the press under way, and no lift after it", () => {
    const target = new EventTarget();
    ignoreLift(target);
    expect(raise(target, "touchend")).toBe(true);
    expect(raise(target, "touchend")).toBe(false);
  });

  it("lets the next tap through when the press ended without a lift", () => {
    const target = new EventTarget();
    ignoreLift(target);
    raise(target, "touchcancel");
    expect(raise(target, "touchend")).toBe(false);
  });

  it("lets a new touch's lift through when the press was made without one", () => {
    const target = new EventTarget();
    ignoreLift(target);
    raise(target, "touchstart");
    expect(raise(target, "touchend")).toBe(false);
  });
});
