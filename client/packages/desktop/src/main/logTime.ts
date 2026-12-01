/**
 * `at` as the time of day the reader's clock showed, to the millisecond (`14:03:27.418`), for
 * the lines the shell passes on from the capture helper.
 */
export function logTime(at: Date): string {
  const two = (value: number) => String(value).padStart(2, "0");
  return (
    `${two(at.getHours())}:${two(at.getMinutes())}:${two(at.getSeconds())}.` +
    String(at.getMilliseconds()).padStart(3, "0")
  );
}
