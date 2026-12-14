/**
 * The times a message may be scheduled for, and the ones the schedule dialog offers outright.
 * The bounds are the deployment's (`Limits`), so the form refuses what the server would.
 */

import {
  type CalendarDateTime,
  fromDate,
  getLocalTimeZone,
  toCalendarDateTime,
} from "@internationalized/date";
import type { Limits } from "@aspen/protocol";
import { format, type Messages } from "@/i18n/messages";

/** How far ahead a message may be scheduled, as the deployment's limits say. */
export type ScheduleBounds = Pick<Limits, "scheduledMinAheadSeconds" | "scheduledMaxAheadSeconds">;

/** Why a time cannot be scheduled for, with the bound it is past. */
export interface TimeProblem {
  readonly kind: "tooSoon" | "tooFar";
  readonly bounds: ScheduleBounds;
}

/** How a time a message is scheduled for is written wherever one is shown. */
export const SCHEDULED_TIME_FORMAT: Intl.DateTimeFormatOptions = {
  weekday: "short",
  year: "numeric",
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
};

/** The hour of the morning the dialog's "morning" choices mean, on the reader's own clock. */
const MORNING_HOUR = 9;

export type QuickTime = "inAnHour" | "tomorrow" | "nextMonday";

/**
 * The times offered outright as of `now`, on the reader's clock: an hour from now, tomorrow
 * morning, and the coming Monday's morning, which is left out when tomorrow is that Monday.
 */
export function quickTimes(now: Date): { key: QuickTime; at: Date }[] {
  const inAnHour = new Date(now.getTime() + 60 * 60 * 1000);
  inAnHour.setSeconds(0, 0);
  const tomorrow = new Date(now);
  tomorrow.setDate(tomorrow.getDate() + 1);
  tomorrow.setHours(MORNING_HOUR, 0, 0, 0);
  const monday = new Date(now);
  // Days until the next Monday (day 1), a week on when today is one.
  monday.setDate(monday.getDate() + ((8 - monday.getDay()) % 7 || 7));
  monday.setHours(MORNING_HOUR, 0, 0, 0);
  const times: { key: QuickTime; at: Date }[] = [
    { key: "inAnHour", at: inAnHour },
    { key: "tomorrow", at: tomorrow },
  ];
  if (monday.getTime() !== tomorrow.getTime()) {
    times.push({ key: "nextMonday", at: monday });
  }
  return times;
}

/** `date` as the date field holds it: the reader's own date and time, with no time zone. */
export function localDateTime(date: Date): CalendarDateTime {
  return toCalendarDateTime(fromDate(date, getLocalTimeZone()));
}

/** The moment the date field's value names on the reader's clock. */
export function toDate(value: CalendarDateTime): Date {
  return value.toDate(getLocalTimeZone());
}

/**
 * Why `at` cannot be scheduled for as of `now`, if it cannot; none while the deployment's bounds
 * are not known, which the server then holds it to.
 */
export function timeProblem(
  at: Date,
  now: Date,
  bounds: ScheduleBounds | undefined,
): TimeProblem | null {
  if (bounds === undefined) {
    return null;
  }
  const ahead = at.getTime() - now.getTime();
  if (ahead < bounds.scheduledMinAheadSeconds * 1000) {
    return { kind: "tooSoon", bounds };
  }
  return ahead > bounds.scheduledMaxAheadSeconds * 1000 ? { kind: "tooFar", bounds } : null;
}

/** What a time out of bounds (`timeProblem`) is refused with, wherever one is. */
export function describeTimeProblem(m: Messages, { kind, bounds }: TimeProblem): string {
  return kind === "tooSoon"
    ? format(m.scheduled.tooSoon, { minutes: Math.ceil(bounds.scheduledMinAheadSeconds / 60) })
    : format(m.scheduled.tooFar, {
        years: Math.floor(bounds.scheduledMaxAheadSeconds / (365 * 86_400)),
      });
}
