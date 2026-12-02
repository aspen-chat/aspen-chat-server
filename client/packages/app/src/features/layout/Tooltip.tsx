import {
  OverlayArrow,
  Tooltip as AriaTooltip,
  TooltipTrigger,
  TooltipTriggerStateContext,
} from "react-aria-components";
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type ContextType,
  type ReactNode,
  type RefObject,
} from "react";
import { TooltipOnceOpen } from "@/features/layout/OnceOpen";

/** How long the pointer rests on something before its tooltip shows. */
const DELAY_MS = 400;

/**
 * A hover and focus tooltip for an icon-only control. Wrap the control: the child must be a
 * React Aria `Button` (or another focusable trigger) so the tooltip follows both the pointer
 * and keyboard focus. The text should match the control's accessible name.
 */
export function Tooltip({ text, children }: { text: string; children: ReactNode }) {
  return (
    <TooltipTrigger delay={DELAY_MS} closeDelay={0}>
      {children}
      <TooltipOnceOpen>
        <Bubble text={text} />
      </TooltipOnceOpen>
    </TooltipTrigger>
  );
}

/**
 * Says why a control is disabled, while `reason` is given: in a tooltip when the pointer rests
 * on it, and to assistive technology as text after it, since a disabled control takes no focus
 * for a tooltip to follow. React Aria gives a disabled control no hover, and a disabled button
 * no pointer events at all, so the pointer is watched on a box around it that the control lets
 * the pointer through to.
 */
export function DisabledReason({
  reason,
  className,
  children,
}: {
  reason: string | undefined;
  /** Added to the box's own, to place it as the control alone would be (`self-start`). */
  className?: string;
  children: ReactNode;
}) {
  const box = useRef<HTMLDivElement>(null);
  const timer = useRef<number | undefined>(undefined);
  const [open, setOpen] = useState(false);
  useEffect(
    () => () => {
      window.clearTimeout(timer.current);
    },
    [],
  );
  // A tooltip outside a `TooltipTrigger` reads whether it is open from this, which the trigger
  // would otherwise give it.
  const state = useMemo(
    (): NonNullable<ContextType<typeof TooltipTriggerStateContext>> => ({
      isOpen: open,
      shouldSkipAnimation: false,
      open: () => {
        setOpen(true);
      },
      close: () => {
        setOpen(false);
      },
    }),
    [open],
  );
  if (reason === undefined) {
    return children;
  }
  return (
    <div
      ref={box}
      onPointerEnter={() => {
        timer.current = window.setTimeout(() => {
          setOpen(true);
        }, DELAY_MS);
      }}
      onPointerLeave={() => {
        window.clearTimeout(timer.current);
        setOpen(false);
      }}
      className={
        "flex flex-col *:pointer-events-none" + (className === undefined ? "" : " " + className)
      }
    >
      {children}
      <span className="sr-only">{reason}</span>
      {open && (
        <TooltipTriggerStateContext.Provider value={state}>
          <Bubble text={reason} triggerRef={box} isOpen />
        </TooltipTriggerStateContext.Provider>
      )}
    </div>
  );
}

function Bubble({
  text,
  ...standalone
}: {
  text: string;
  triggerRef?: RefObject<HTMLElement | null>;
  isOpen?: boolean;
}) {
  return (
    <AriaTooltip
      {...standalone}
      offset={6}
      className="rounded-md border border-line bg-surface-raised px-2 py-1 text-xs text-ink shadow-md"
    >
      <OverlayArrow>
        <svg
          width={8}
          height={8}
          viewBox="0 0 8 8"
          aria-hidden="true"
          className="fill-surface-raised stroke-line"
        >
          <path d="M0 0 L4 4 L8 0" />
        </svg>
      </OverlayArrow>
      {text}
    </AriaTooltip>
  );
}
