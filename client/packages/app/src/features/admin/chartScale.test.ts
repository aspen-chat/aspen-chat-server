import { describe, expect, it } from "vitest";
import vectors from "../../../../../../spec/chart_vectors.json";
import { labelledSteps, nearestStep, runs, scaleOf } from "./chartScale";

describe("the charts' arithmetic both clients share", () => {
  it.each(vectors.scales)("scales a largest value of $top", ({ top, step, ceiling, ticks }) => {
    expect(scaleOf(top)).toEqual({ step, ceiling, ticks });
  });

  it.each(vectors.labelledSteps)(
    "names $count steps across $plotWidth",
    ({ count, plotWidth, steps }) => {
      expect(labelledSteps(count, plotWidth)).toEqual(steps);
    },
  );

  it.each(vectors.nearestSteps)(
    "finds the step at $offset across $plotWidth of $count",
    ({ offset, plotWidth, count, step }) => {
      expect(nearestStep(offset, plotWidth, count)).toBe(step);
    },
  );

  it.each(vectors.runs)("breaks $values", ({ values, runs: expected }) => {
    expect(runs(values)).toEqual(expected);
  });
});
