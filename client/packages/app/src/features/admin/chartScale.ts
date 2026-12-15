/**
 * The arithmetic of `LineChart`: round-number gridlines from zero, which steps the axis names,
 * which step a pointer is at, and where a line breaks. `spec/chart_vectors.json` holds it to the
 * GPUI client's `aspen_client_core::chart`.
 */

/** How many gridlines above zero a chart aims for. */
export const Y_TICKS = 4;

/** The room one date on the x-axis takes, so as many fit as the chart's width allows. */
export const X_LABEL_SPACE = 90;

/** A round step for ticks spanning `span`: 1, 2, or 5 times a power of ten, never below one. */
export function niceStep(span: number, ticks: number): number {
  const rough = Math.max(span / ticks, 1);
  const magnitude = 10 ** Math.floor(Math.log10(rough));
  const fraction = rough / magnitude;
  const nice = fraction <= 1 ? 1 : fraction <= 2 ? 2 : fraction <= 5 ? 5 : 10;
  return Math.max(1, nice * magnitude);
}

/** The gridlines of a chart whose largest value is `top`: their step, the plot's top, and each. */
export function scaleOf(top: number): { step: number; ceiling: number; ticks: number[] } {
  const highest = Math.max(top, 0);
  const step = niceStep(highest, Y_TICKS);
  const ceiling = Math.max(step * Math.ceil(highest / step), step);
  const ticks = Array.from({ length: Math.round(ceiling / step) + 1 }, (_, i) => i * step);
  return { step, ceiling, ticks };
}

/**
 * The steps the x-axis names, of `count` steps across a plot `plotWidth` wide: as many as fit,
 * at least the first and the last, spread evenly between them.
 */
export function labelledSteps(count: number, plotWidth: number): number[] {
  if (count === 0) {
    return [];
  }
  const labels = Math.min(Math.max(Math.floor(plotWidth / X_LABEL_SPACE), 2), count);
  return Array.from(
    new Set(
      Array.from({ length: labels }, (_, i) =>
        Math.round((i / Math.max(labels - 1, 1)) * (count - 1)),
      ),
    ),
  );
}

/** The step nearest a pointer `offset` across a plot `plotWidth` wide, of `count` steps. */
export function nearestStep(offset: number, plotWidth: number, count: number): number | null {
  if (count === 0) {
    return null;
  }
  const index = Math.round((offset / Math.max(plotWidth, 1)) * (count - 1));
  return Math.min(Math.max(index, 0), count - 1);
}

/**
 * The unbroken runs of a line: each the steps, with their values, at which it has a value with
 * one at the step before. A value alone between two gaps is a run of one, drawn as a dot.
 */
export function runs(values: readonly (number | null)[]): [number, number][][] {
  const found: [number, number][][] = [];
  let joined = false;
  values.forEach((value, i) => {
    if (value === null) {
      joined = false;
      return;
    }
    const last = found[found.length - 1];
    if (joined && last !== undefined) {
      last.push([i, value]);
    } else {
      found.push([[i, value]]);
    }
    joined = true;
  });
  return found;
}
