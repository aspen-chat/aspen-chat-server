import type { DeploymentSettings, DeploymentSettingsUpdateRequest } from "@aspen/protocol";
import { useCallback, useState } from "react";
import { Button, Form, Input, Label, NumberField, Text } from "react-aria-components";
import { useSync } from "@/api/hooks";
import { problemText } from "@/api/problemText";
import { ReadFailed, Section } from "@/features/admin/AdminDashboard";
import { useAdminRead } from "@/features/admin/useAdminRead";
import {
  alertClass,
  fieldClass,
  hintClass,
  inputClass,
  labelClass,
  primaryButtonClass,
} from "@/features/auth/styles";
import { ChoiceCheckbox } from "@/features/layout/choices";
import { LoadingLabel } from "@/features/layout/Skeleton";
import { limitProp, useLimits } from "@/features/auth/deploymentProfile";
import { useMessages } from "@/i18n/context";
import { settingAnchor, type SettingId } from "@/features/settings-search/anchor";

/** The largest count the server keeps, as `INTEGER`. */
const MAX_COUNT = 2_147_483_647;

type Toggle =
  | "registrationInviteRequired"
  | "requireTwoFactor"
  | "botsEnabled"
  | "fileTransfers"
  | "emailRequired"
  | "emailVerificationRequired"
  | "newsletterEnabled";
type Count =
  | "botsMaxPerUser"
  | "largeCommunityMembers"
  | "customEmojiLimit"
  | "uploadQuotaGib"
  | "evidenceRetentionDays"
  | "manaMaxRecharge"
  | "manaMax"
  | "manaAttachmentCost";
type StreamSize = "eventStreamMib" | "voiceReportStreamMib";

/**
 * The deployment's policies, for holders of Manage deployment settings: whether registering
 * takes an invite, whether every account needs a second factor, email (an address to register, a
 * verified one to use the server, and a newsletter, each offered only where the server can send
 * mail), bots, the limits on communities and on uploads, how long deleted messages' files are
 * kept for reports, files in calls, channels' mana, and how much of NATS's memory each stream
 * takes. A change reaches every server at once.
 */
export function DeploymentSettingsSection() {
  const m = useMessages();
  const sync = useSync();
  const load = useCallback(() => sync.admin.deploymentSettings(), [sync]);
  const settings = useAdminRead(load);
  return (
    <Section
      id="deployment-policies"
      title={m.admin.policiesTitle}
      hint={m.admin.policiesHint}
      setting="admin.policies"
    >
      {settings.error !== null && <ReadFailed error={settings.error} onRetry={settings.reload} />}
      {settings.data === undefined && settings.error === null && <LoadingLabel />}
      {settings.data !== undefined && <PoliciesForm initial={settings.data} />}
    </Section>
  );
}

/**
 * The policies' fields, starting from what the server has; saving sends only what changed, and
 * the server's answer is what the fields then start from.
 */
function PoliciesForm({ initial }: { initial: DeploymentSettings }) {
  const m = useMessages();
  const limits = useLimits();
  const sync = useSync();
  const [saved, setSaved] = useState(initial);
  const [draft, setDraft] = useState(initial);
  const [saving, setSaving] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const change: DeploymentSettingsUpdateRequest = Object.fromEntries(
    (Object.keys(draft) as (keyof DeploymentSettings)[])
      .filter((key) => draft[key] !== saved[key])
      .map((key) => [key, draft[key]]),
  );
  const changed = Object.keys(change).length > 0;
  const streamSizes: Partial<Pick<DeploymentSettings, "eventStreamMib" | "voiceReportStreamMib">> =
    saved;

  function set<K extends keyof DeploymentSettings>(key: K, value: DeploymentSettings[K]) {
    setDraft((d) => ({ ...d, [key]: value }));
    setDone(false);
  }

  const toggle = (
    key: Toggle,
    setting: SettingId,
    label: string,
    hint?: string,
    isDisabled = false,
  ) => (
    <ChoiceCheckbox
      setting={setting}
      isSelected={draft[key]}
      onChange={(value) => {
        set(key, value);
      }}
      label={label}
      isDisabled={isDisabled}
      {...(hint === undefined ? {} : { hint })}
    />
  );
  // Without mail, what needs it cannot be turned on; one already on can still be turned off.
  const noMail = !draft.emailAvailable;
  const emailToggle = (key: Toggle, setting: SettingId, label: string, hint: string) =>
    toggle(key, setting, label, hint, noMail && !draft[key]);
  const count = (key: Count, setting: SettingId, label: string, hint?: string, least = 0) => (
    <NumberField
      {...settingAnchor(setting)}
      value={draft[key]}
      onChange={(value) => {
        set(key, Number.isNaN(value) ? saved[key] : value);
      }}
      minValue={least}
      maxValue={MAX_COUNT}
      formatOptions={{ maximumFractionDigits: 0 }}
      className={fieldClass}
    >
      <Label className={labelClass}>{label}</Label>
      <Input className={inputClass + " sm:max-w-40"} />
      {hint !== undefined && (
        <Text slot="description" className={hintClass}>
          {hint}
        </Text>
      )}
    </NumberField>
  );
  // Empty is automatic, which the server keeps as `null`.
  const streamSize = (key: StreamSize, setting: SettingId, label: string) => (
    <NumberField
      {...settingAnchor(setting)}
      value={draft[key] ?? NaN}
      onChange={(value) => {
        set(key, Number.isNaN(value) ? null : value);
      }}
      {...limitProp("minValue", limits?.natsStreamMinMib)}
      maxValue={MAX_COUNT}
      formatOptions={{ maximumFractionDigits: 0 }}
      className={fieldClass}
    >
      <Label className={labelClass}>{label}</Label>
      <Input placeholder={m.admin.streamSizeAutomatic} className={inputClass + " sm:max-w-40"} />
    </NumberField>
  );

  return (
    <Form
      aria-label={m.admin.policiesTitle}
      onSubmit={(event) => {
        event.preventDefault();
        setSaving(true);
        setError(null);
        void sync.admin
          .updateDeploymentSettings(change)
          .then((now) => {
            setSaved(now);
            setDraft(now);
            setDone(true);
          })
          .catch((e: unknown) => {
            setError(problemText(e));
          })
          .finally(() => {
            setSaving(false);
          });
      }}
      className="flex flex-col gap-4"
    >
      <div className="flex flex-col gap-2">
        {toggle(
          "registrationInviteRequired",
          "admin.policies.registrationInviteRequired",
          m.admin.registrationInviteRequired,
          m.admin.registrationInviteRequiredHint,
        )}
        {toggle(
          "requireTwoFactor",
          "admin.policies.requireTwoFactor",
          m.admin.requireTwoFactor,
          m.admin.requireTwoFactorHint,
        )}
        {toggle(
          "botsEnabled",
          "admin.policies.botsEnabled",
          m.admin.botsEnabled,
          m.admin.botsEnabledHint,
        )}
        {toggle(
          "fileTransfers",
          "admin.policies.fileTransfers",
          m.admin.fileTransfersAllowed,
          m.admin.fileTransfersAllowedHint,
        )}
      </div>
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-2 text-sm font-semibold text-ink-muted">
          {m.admin.emailHeading}
        </legend>
        {noMail && <p className={hintClass}>{m.admin.emailUnavailable}</p>}
        {emailToggle(
          "emailRequired",
          "admin.policies.emailRequired",
          m.admin.emailRequired,
          m.admin.emailRequiredHint,
        )}
        {emailToggle(
          "emailVerificationRequired",
          "admin.policies.emailVerificationRequired",
          m.admin.emailVerificationRequired,
          m.admin.emailVerificationRequiredHint,
        )}
        {emailToggle(
          "newsletterEnabled",
          "admin.policies.newsletterEnabled",
          m.admin.newsletterEnabled,
          m.admin.newsletterEnabledHint,
        )}
      </fieldset>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        {count("botsMaxPerUser", "admin.policies.botsMaxPerUser", m.admin.botsMaxPerUser)}
        {count(
          "largeCommunityMembers",
          "admin.policies.largeCommunityMembers",
          m.admin.largeCommunityMembers,
          m.admin.largeCommunityMembersHint,
        )}
        {count("customEmojiLimit", "admin.policies.customEmojiLimit", m.admin.customEmojiLimit)}
        {count(
          "uploadQuotaGib",
          "admin.policies.uploadQuotaGib",
          m.admin.uploadQuotaGib,
          m.admin.uploadQuotaGibHint,
        )}
        {count(
          "evidenceRetentionDays",
          "admin.policies.evidenceRetentionDays",
          m.admin.evidenceRetentionDays,
          m.admin.evidenceRetentionDaysHint,
        )}
      </div>
      <fieldset className="flex flex-col gap-2" {...settingAnchor("admin.policies.mana")}>
        <legend className="mb-2 text-sm font-semibold text-ink-muted">{m.admin.manaHeading}</legend>
        <p className={hintClass}>{m.admin.manaHint}</p>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          {count(
            "manaMaxRecharge",
            "admin.policies.manaMaxRecharge",
            m.admin.manaMaxRecharge,
            m.admin.manaMaxRechargeHint,
            1,
          )}
          {count("manaMax", "admin.policies.manaMax", m.admin.manaMax, m.admin.manaMaxHint, 1)}
          {count(
            "manaAttachmentCost",
            "admin.policies.manaAttachmentCost",
            m.admin.manaAttachmentCost,
            m.admin.manaAttachmentCostHint,
          )}
        </div>
      </fieldset>
      {/* A deployment that predates the sizes gives none, and would refuse them. */}
      {streamSizes.eventStreamMib !== undefined &&
        streamSizes.voiceReportStreamMib !== undefined && (
          <fieldset className="flex flex-col gap-2" {...settingAnchor("admin.policies.streams")}>
            <legend className="mb-2 text-sm font-semibold text-ink-muted">
              {m.admin.streamsHeading}
            </legend>
            <p className={hintClass}>{m.admin.streamsHint}</p>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              {streamSize(
                "eventStreamMib",
                "admin.policies.eventStreamMib",
                m.admin.eventStreamMib,
              )}
              {streamSize(
                "voiceReportStreamMib",
                "admin.policies.voiceReportStreamMib",
                m.admin.voiceReportStreamMib,
              )}
            </div>
          </fieldset>
        )}
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
      <div className="flex items-center gap-3">
        <Button type="submit" isDisabled={saving || !changed} className={primaryButtonClass}>
          {saving ? m.admin.savingSettings : m.admin.saveSettings}
        </Button>
        {done && (
          <span role="status" className="text-sm text-ink-muted">
            {m.admin.settingsSaved}
          </span>
        )}
      </div>
    </Form>
  );
}
