import type { Motion } from "@/features/layout/motion";

/**
 * How long a setting is looked for after its tab or dialog opens. A tab or dialog whose content
 * is read from the server shows it only once the read answers.
 */
export const REVEAL_WAIT_MS = 10_000;

/**
 * How long the outline stays before it fades, whatever the animation speed: it says where the
 * reader was taken, which they need time to see.
 */
export const HIGHLIGHT_HOLD_MS = 1000;

/** The attribute the outline is drawn by (`styles.css`): `on`, then `fading`. */
const HIGHLIGHT = "data-setting-highlight";

/** The element of the setting `id` once it is in the document, or `null` if it is not in time. */
export function waitForSetting(
  id: string,
  signal: AbortSignal,
  timeoutMs = REVEAL_WAIT_MS,
): Promise<HTMLElement | null> {
  const find = () => document.querySelector<HTMLElement>(`[data-setting="${CSS.escape(id)}"]`);
  const present = find();
  if (present !== null) {
    return Promise.resolve(present);
  }
  return new Promise((resolve) => {
    const observer = new MutationObserver(() => {
      const found = find();
      if (found !== null) {
        finish(found);
      }
    });
    const timer = window.setTimeout(() => {
      finish(null);
    }, timeoutMs);
    const abort = () => {
      finish(null);
    };
    function finish(element: HTMLElement | null) {
      observer.disconnect();
      window.clearTimeout(timer);
      signal.removeEventListener("abort", abort);
      resolve(element);
    }
    if (signal.aborted) {
      finish(null);
      return;
    }
    signal.addEventListener("abort", abort);
    observer.observe(document.body, { childList: true, subtree: true });
  });
}

/**
 * Scrolls `element` to the middle of its scroller, moves focus into it without scrolling again,
 * and outlines it in the accent colour for `HIGHLIGHT_HOLD_MS` before the outline fades over
 * `--motion-slow`. Where motion is reduced it jumps rather than glides; where it is off, the
 * outline goes at once when its time is up. Aborting `signal` takes the outline away.
 */
export function revealSetting(element: HTMLElement, motion: Motion, signal: AbortSignal): void {
  element.scrollIntoView({
    block: "center",
    inline: "nearest",
    behavior: motion.off || motion.reduced ? "instant" : "smooth",
  });
  focusWithin(element);
  element.setAttribute(HIGHLIGHT, "on");
  const clear = () => {
    window.clearTimeout(hold);
    element.removeAttribute(HIGHLIGHT);
    element.removeEventListener("animationend", clear);
    signal.removeEventListener("abort", clear);
  };
  const hold = window.setTimeout(() => {
    if (motion.off) {
      clear();
      return;
    }
    element.addEventListener("animationend", clear);
    element.setAttribute(HIGHLIGHT, "fading");
  }, HIGHLIGHT_HOLD_MS);
  signal.addEventListener("abort", clear);
}

/** Focuses `element`, or the first control in it, so the keyboard carries on from there. */
function focusWithin(element: HTMLElement): void {
  const target = element.matches(FOCUSABLE)
    ? element
    : element.querySelector<HTMLElement>(FOCUSABLE);
  target?.focus({ preventScroll: true });
}

const FOCUSABLE =
  "button:not([disabled]), input:not([disabled]):not([type='hidden']), select:not([disabled]), " +
  "textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])";
