import { feelPress } from "@/features/messages/haptics";

/**
 * What every long press does as it takes, whatever it opens: it is felt in the hand
 * (`feelPress`), and the finger's lift is no tap. The browser takes a held finger's lift for a
 * tap where it lifts, focusing and clicking what is there, and what the press opened (a sheet
 * sliding up under the finger, a menu beside it) may by then be there: the lift would focus
 * one of its quick reactions rather than leave focus on the sheet, and click it.
 */
export function tookLongPress(): void {
  feelPress();
  ignoreLift(window);
}

/**
 * Cancels the lift of the touch under way at `target`, which keeps the browser from raising
 * the mouse events and the click it would follow it with. Only that touch's: a touch ending
 * another way, or a new one beginning (the press was made without one, as a pen's may be),
 * stops listening, so no later tap is lost.
 */
export function ignoreLift(target: EventTarget): void {
  const stop = () => {
    target.removeEventListener("touchend", lifted, true);
    target.removeEventListener("touchcancel", stop, true);
    target.removeEventListener("touchstart", stop, true);
  };
  const lifted = (event: Event) => {
    if ((event as TouchEvent).touches.length === 0) {
      event.preventDefault();
      stop();
    }
  };
  target.addEventListener("touchend", lifted, { capture: true, passive: false });
  target.addEventListener("touchcancel", stop, true);
  target.addEventListener("touchstart", stop, true);
}
