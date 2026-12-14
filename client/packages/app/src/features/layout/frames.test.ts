import { describe, expect, it } from "vitest";
import { PLAYER_FRAME, PLUGIN_VIEW_FRAME } from "./frames";

describe("frames", () => {
  it("give a plugin's view no origin of its own and no delegated features", () => {
    expect(PLUGIN_VIEW_FRAME.sandbox.split(" ")).not.toContain("allow-same-origin");
    expect(PLUGIN_VIEW_FRAME.allow).toBeUndefined();
    expect(PLUGIN_VIEW_FRAME.referrerPolicy).toBe("no-referrer");
  });

  it("let a provider's player play", () => {
    expect(PLAYER_FRAME.allow?.split("; ")).toContain("autoplay");
  });
});
