import { DEVELOPER_MODE, ID_WIZARD } from "@aspen/protocol";
import { usePreference, useSync } from "@/api/hooks";
import { BotOffers } from "@/features/bots/BotOffers";
import { BotsDialog } from "@/features/bots/BotsDialog";
import { ChoiceCheckbox } from "@/features/layout/choices";
import { DisabledReason } from "@/features/layout/Tooltip";
import { useMessages } from "@/i18n/context";
import { planeClass } from "@/features/invites/dialog";

/**
 * The opt-in to developer mode, and what it opens: the ID wizard and the user's bots, shown
 * disabled until it is on, each saying so where the pointer rests on it. The ID wizard keeps
 * its choice while developer mode is off. Bots others offer the user show here whether or not
 * it is on.
 */
export function DeveloperSection() {
  const m = useMessages();
  const sync = useSync();
  const on = usePreference(DEVELOPER_MODE);
  const wizard = usePreference(ID_WIZARD);
  const reason = on ? undefined : m.bots.developerModeRequired;
  return (
    <section aria-labelledby="settings-developer" className={planeClass}>
      <h3 id="settings-developer" className="text-lg font-semibold text-ink-muted">
        {m.bots.developerMode}
      </h3>
      <ChoiceCheckbox
        isSelected={on}
        onChange={(selected) => {
          void sync.preferences.set(DEVELOPER_MODE, selected);
        }}
        label={m.bots.developerMode}
        hint={m.bots.developerModeHint}
        setting="user.developer.mode"
      />
      <DisabledReason reason={reason}>
        <ChoiceCheckbox
          isSelected={wizard}
          isDisabled={!on}
          onChange={(selected) => {
            void sync.preferences.set(ID_WIZARD, selected);
          }}
          label={m.bots.idWizard}
          hint={m.bots.idWizardHint}
          setting="user.developer.idWizard"
        />
      </DisabledReason>
      <DisabledReason reason={reason} className="self-start">
        <BotsDialog isDisabled={!on} />
      </DisabledReason>
      <BotOffers />
    </section>
  );
}
