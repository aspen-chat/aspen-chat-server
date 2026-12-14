import type { Limits } from "@aspen/protocol";
import { format, type Messages } from "@/i18n/messages";

/** What a new password must be, as a form's hint says it; `null` while the limits are not known. */
export function passwordHint(m: Messages, limits: Limits | undefined): string | null {
  return limits === undefined ? null : format(m.passwordHint, { min: limits.passwordMinBytes });
}

/**
 * Why `password` is refused before a round trip: shorter than the deployment allows
 * (`Limits.passwordMinBytes`, counted, as the server counts it, in bytes of UTF-8); `null` when
 * it is not, or the limits are not known. The server remains the authority and reports
 * `passwordRequirementsNotMet` when the two disagree.
 */
export function shortPassword(
  m: Messages,
  password: string,
  limits: Limits | undefined,
): string | null {
  return limits !== undefined && new TextEncoder().encode(password).length < limits.passwordMinBytes
    ? passwordHint(m, limits)
    : null;
}
