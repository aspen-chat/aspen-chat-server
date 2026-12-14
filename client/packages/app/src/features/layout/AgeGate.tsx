import { useEffect, useState, type ReactNode } from "react";
import { Button, Dialog, Modal, ModalOverlay } from "react-aria-components";
import { ageGateAfter, canAskAge, deviceAgeSignal, storeAgeAnswer } from "@/api/ageGate";
import {
  accentButtonClass,
  dialogClass,
  modalClass,
  overlayClass,
  secondaryButtonClass,
} from "@/features/invites/dialog";
import { DialogHeading } from "@/features/layout/DialogHeading";
import { useMessages } from "@/i18n/context";

/** Where the gate stands: still asking the device, open, asking the person, or closed. */
type Gate = "checking" | "open" | "asking" | "blocked";

/**
 * Aspen is for adults only, and nothing of it shows until this lets it. The mobile apps first
 * ask the device (`deviceAgeSignal`): a range starting below 18 closes the app for this launch,
 * and one starting at 18 or above opens it. Where the device gives none, as on the web and the
 * desktop app, which cannot ask, the person is asked whether they are 18 or older: a "Yes" is
 * kept for the install and not asked again, and a "No" closes the app and keeps it closed for
 * three days (`storedAgeAnswer`), after which the question is asked again. Closed, the app shows
 * only that its person must be 18 or older.
 */
export function AgeGate({ children }: { children: ReactNode }) {
  const m = useMessages();
  const [gate, setGate] = useState<Gate>(() =>
    canAskAge() ? "checking" : ageGateAfter("none", new Date()),
  );
  useEffect(() => {
    if (!canAskAge()) {
      return;
    }
    let current = true;
    void deviceAgeSignal().then((signal) => {
      if (current) {
        setGate(ageGateAfter(signal, new Date()));
      }
    });
    return () => {
      current = false;
    };
  }, []);
  switch (gate) {
    case "checking":
      return <main aria-busy="true" className="min-h-full bg-surface" />;
    case "open":
      return children;
    case "asking":
    case "blocked":
      return (
        <main className="min-h-full bg-surface">
          <ModalOverlay
            isOpen
            isDismissable={false}
            isKeyboardDismissDisabled
            className={overlayClass}
          >
            <Modal className={modalClass}>
              {gate === "asking" ? (
                <Dialog role="alertdialog" className={dialogClass}>
                  <DialogHeading closeButton={false}>{m.ageGate.question}</DialogHeading>
                  <div className="flex justify-end gap-2">
                    <Button
                      onPress={() => {
                        storeAgeAnswer(false, new Date());
                        setGate("blocked");
                      }}
                      className={secondaryButtonClass}
                    >
                      {m.ageGate.no}
                    </Button>
                    <Button
                      onPress={() => {
                        storeAgeAnswer(true, new Date());
                        setGate("open");
                      }}
                      className={accentButtonClass}
                    >
                      {m.ageGate.yes}
                    </Button>
                  </div>
                </Dialog>
              ) : (
                <Dialog role="alertdialog" className={dialogClass}>
                  <DialogHeading closeButton={false}>{m.ageGate.blocked}</DialogHeading>
                </Dialog>
              )}
            </Modal>
          </ModalOverlay>
        </main>
      );
  }
}
