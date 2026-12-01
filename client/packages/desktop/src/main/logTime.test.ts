import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { logTime } from "./logTime.ts";

void describe("logTime", () => {
  void it("writes the local time of day to the millisecond, padded", () => {
    assert.equal(logTime(new Date(2026, 10, 24, 9, 5, 7, 8)), "09:05:07.008");
    assert.equal(logTime(new Date(2026, 10, 24, 23, 59, 59, 999)), "23:59:59.999");
  });
});
