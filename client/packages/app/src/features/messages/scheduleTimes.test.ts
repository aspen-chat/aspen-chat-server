import { describe, expect, it } from "vitest";
import spec from "../../../../../../spec/schedule_time_vectors.json";
import {
  localDateTime,
  quickTimes,
  timeProblem,
  toDate,
  type ScheduleBounds,
} from "@/features/messages/scheduleTimes";

describe("quickTimes", () => {
  it("offers an hour on, tomorrow morning, and the coming Monday's", () => {
    // A Thursday afternoon.
    const now = new Date(2026, 10, 5, 15, 38, 42);
    const times = quickTimes(now);
    expect(times.map((time) => time.key)).toEqual(["inAnHour", "tomorrow", "nextMonday"]);
    expect(times[0]?.at).toEqual(new Date(2026, 10, 5, 16, 38, 0));
    expect(times[1]?.at).toEqual(new Date(2026, 10, 6, 9, 0, 0));
    expect(times[2]?.at).toEqual(new Date(2026, 10, 9, 9, 0, 0));
  });

  it("leaves Monday out on a Sunday, when tomorrow is that Monday", () => {
    const sunday = new Date(2026, 10, 8, 10, 0, 0);
    expect(quickTimes(sunday).map((time) => time.key)).toEqual(["inAnHour", "tomorrow"]);
  });

  it("means the Monday a week on when today is a Monday", () => {
    const monday = new Date(2026, 10, 9, 8, 0, 0);
    expect(quickTimes(monday).at(-1)).toEqual({
      key: "nextMonday",
      at: new Date(2026, 10, 16, 9, 0, 0),
    });
  });
});

describe("the date field's values", () => {
  it("are the reader's own date and time, and name the same moment back", () => {
    const at = new Date(2027, 0, 3, 7, 5, 0);
    const held = localDateTime(at);
    expect([held.year, held.month, held.day, held.hour, held.minute]).toEqual([2027, 1, 3, 7, 5]);
    expect(toDate(held)).toEqual(at);
  });
});

describe("timeProblem", () => {
  const now = new Date(2026, 10, 5, 12, 0, 0);
  const bounds: ScheduleBounds = {
    scheduledMinAheadSeconds: 60,
    scheduledMaxAheadSeconds: 730 * 86_400,
  };
  const farthest = bounds.scheduledMaxAheadSeconds * 1000;
  const kind = (at: Date) => timeProblem(at, now, bounds)?.kind ?? null;

  it("refuses under the deployment's least ahead and over its most", () => {
    expect(kind(new Date(now.getTime() + 30_000))).toBe("tooSoon");
    expect(kind(new Date(now.getTime() - 1))).toBe("tooSoon");
    expect(kind(new Date(now.getTime() + farthest + 1))).toBe("tooFar");
  });

  it("takes anything between", () => {
    expect(kind(new Date(now.getTime() + 60_000))).toBeNull();
    expect(kind(new Date(now.getTime() + farthest))).toBeNull();
  });

  it("refuses nothing before the deployment's bounds are known", () => {
    expect(timeProblem(new Date(now.getTime() - 1), now, undefined)).toBeNull();
  });
});

/** `text`, a date and time written `YYYY-MM-DDTHH:MM:SS`, on the reader's clock. */
function local(text: string): Date {
  const [date = "", time = ""] = text.split("T");
  const [year = 0, month = 1, day = 1] = date.split("-").map(Number);
  const [hour = 0, minute = 0, second = 0] = time.split(":").map(Number);
  return new Date(year, month - 1, day, hour, minute, second);
}

describe("the shared vectors", () => {
  it.each(spec.quickTimes)("quickTimes: $name", ({ now, times }) => {
    expect(quickTimes(local(now))).toEqual(
      times.map(([key, at]) => ({ key, at: local(at ?? "") })),
    );
  });

  it.each(spec.timeProblem)("timeProblem: $name", ({ aheadMs, bounds, problem }) => {
    const now = new Date(2026, 10, 5, 12, 0, 0);
    const known =
      bounds === null
        ? undefined
        : { scheduledMinAheadSeconds: bounds[0] ?? 0, scheduledMaxAheadSeconds: bounds[1] ?? 0 };
    expect(timeProblem(new Date(now.getTime() + aheadMs), now, known)?.kind ?? null).toBe(problem);
  });
});
