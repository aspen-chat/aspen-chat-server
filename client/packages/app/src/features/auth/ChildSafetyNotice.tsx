import { useMessages } from "@/i18n/context";

/**
 * That Aspen has no child safety features and is not for minors, at the foot of every screen
 * someone signs in or creates an account on: sign-in and create account, which an invite link
 * opens on signed out, and the return from an identity provider.
 */
export function ChildSafetyNotice() {
  const m = useMessages();
  return (
    <p className="max-w-md text-center text-sm text-balance text-ink-muted">
      {m.ageGate.childSafety}
    </p>
  );
}
