import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";

/** From how near the limit the message box counts what is written. */
const COUNT_WITHIN = 1_000;

/**
 * Beneath a message box: nothing while the text is well within the deployment's limit, `max`,
 * or while that is not known; a count of its characters once it nears it, and once over it, a
 * message saying how far, while sending waits.
 */
export function MessageLengthNote({ length, max }: { length: number; max: number | undefined }) {
  const m = useMessages();
  if (max === undefined || length < max - COUNT_WITHIN) {
    return null;
  }
  const over = length > max;
  return (
    <p className={"flex gap-2 text-xs " + (over ? "text-danger" : "text-ink-muted")}>
      {over && (
        <span role="alert" className="flex-1">
          {format(m.messageTooLong, {
            max,
            over: length - max,
          })}
        </span>
      )}
      <span aria-hidden={!over} className="ms-auto tabular-nums">
        {format(m.messageLengthCount, {
          count: length,
          max,
        })}
      </span>
    </p>
  );
}
