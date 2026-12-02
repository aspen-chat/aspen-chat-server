import { useEffect, useState } from "react";
import { ChoiceCheckbox } from "@/features/layout/choices";
import { planeClass } from "@/features/invites/dialog";
import { useMessages } from "@/i18n/context";
import { settingAnchor } from "@/features/settings-search/anchor";

/**
 * The desktop app's choices for running without its window
 * (`packages/desktop/src/main/background.ts`): whether closing the window leaves it in the tray,
 * and whether it opens, hidden, when the reader signs in to the computer. Each shows only where
 * the app offers it, and the plane only where it offers one; both are this install's alone. What
 * the app answers after a change is what the checkboxes show, so a choice the system did not
 * take does not read as made.
 */
export function DesktopSection() {
  const m = useMessages();
  const bridge = window.aspenDesktop?.background;
  const [choices, setChoices] = useState<BackgroundChoices | null>(null);
  useEffect(() => {
    bridge
      ?.choices()
      .then(setChoices)
      .catch((error: unknown) => {
        console.error("the background settings could not be read", error);
      });
  }, [bridge]);
  if (
    bridge === undefined ||
    choices === null ||
    (choices.hideOnClose === null && choices.openAtLogin === null)
  ) {
    return null;
  }
  const choose = (choice: { hideOnClose?: boolean; openAtLogin?: boolean }) => {
    setChoices({ ...choices, ...choice });
    bridge
      .choose(choice)
      .then(setChoices)
      .catch((error: unknown) => {
        console.error("the background settings could not be kept", error);
        bridge
          .choices()
          .then(setChoices)
          .catch((reread: unknown) => {
            console.error("the background settings could not be read", reread);
          });
      });
  };
  const words = m.desktopBackground;
  const mac = window.aspenDesktop?.platform === "darwin";
  return (
    <section
      aria-labelledby="settings-desktop"
      className={planeClass}
      {...settingAnchor("user.desktop")}
    >
      <h3 id="settings-desktop" className="text-lg font-semibold text-ink-muted">
        {words.settings}
      </h3>
      {choices.hideOnClose !== null && (
        <ChoiceCheckbox
          isSelected={choices.hideOnClose}
          onChange={(hideOnClose) => {
            choose({ hideOnClose });
          }}
          label={words.hideOnClose}
          setting="user.desktop.hideOnClose"
          hint={
            window.aspenDesktop?.platform === "linux"
              ? `${words.hideOnCloseHint} ${words.hideOnCloseNoTray}`
              : words.hideOnCloseHint
          }
        />
      )}
      {choices.openAtLogin !== null && (
        <ChoiceCheckbox
          isSelected={choices.openAtLogin}
          onChange={(openAtLogin) => {
            choose({ openAtLogin });
          }}
          label={words.openAtLogin}
          setting="user.desktop.openAtLogin"
          hint={mac ? words.openAtLoginHintMac : words.openAtLoginHint}
        />
      )}
    </section>
  );
}
