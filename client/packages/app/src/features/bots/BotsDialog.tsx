import { ALL_PERMISSIONS, type BotTransfer, type Permission, type User } from "@aspen/protocol";
import { CopyIcon, PlusIcon, RobotIcon } from "@phosphor-icons/react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import {
  Button,
  Dialog,
  DialogTrigger,
  Input,
  Label,
  Modal,
  ModalOverlay,
  TextField,
} from "react-aria-components";
import { useMe, useOwnedBots, useSync } from "@/api/hooks";
import { fieldClass, inputClass, labelClass, primaryButtonClass } from "@/features/auth/styles";
import { botAddLink } from "@/features/bots/botLink";
import { Avatar } from "@/features/communities/Avatar";
import { IconPicker } from "@/features/media/IconPicker";
import { EditProfileDialog } from "@/features/users/EditProfileDialog";
import { PermissionChecklist } from "@/features/community-settings/PermissionChecklist";
import { PeoplePicker } from "@/features/dms/PeoplePicker";
import {
  dangerButtonClass,
  dialogClass,
  fullScreenOverlayClass,
  planeClass,
  planeSurfaceClass,
  secondaryButtonClass,
  touchFullScreenClass,
  widePlanesModalClass,
} from "@/features/invites/dialog";
import { copyText } from "@/features/layout/clipboard";
import { ChoiceCheckbox } from "@/features/layout/choices";
import { DialogHeading } from "@/features/layout/DialogHeading";
import { displayNameOf } from "@/features/users/profile";
import { limitProp, useLimits } from "@/features/auth/deploymentProfile";
import { useMessages } from "@/i18n/context";
import { useDateFormat } from "@/i18n/format";
import { format } from "@/i18n/messages";
import { usePasskeyTransport } from "@/features/auth/passkeyTransport";
import { ReauthProvider } from "@/features/security/reauth";
import { useReauth } from "@/features/security/reauthContext";
import { useSecuritySettings } from "@/features/security/useSecuritySettings";
import { CopyIdButton } from "@/features/layout/CopyId";
import { problemText } from "@/api/problemText";
import { settingAnchor } from "@/features/settings-search/anchor";

const EVERY_PERMISSION: ReadonlySet<Permission> = new Set(ALL_PERMISSIONS);

/**
 * The bots the user owns, opened from developer mode in Settings: making one, and for each,
 * its picture, whether it is public, the link that adds it with the permissions it suggests, a new token,
 * offering it to someone (and withdrawing the offer), and deleting it. A token is shown once,
 * when it is issued. A new token and an offer need a recent verification, which they ask for.
 */
export function BotsDialog({ isDisabled = false }: { isDisabled?: boolean }) {
  const m = useMessages();
  return (
    <DialogTrigger>
      <Button
        isDisabled={isDisabled}
        className={secondaryButtonClass + " flex items-center gap-1.5 self-start"}
        {...settingAnchor("user.developer.bots")}
      >
        <RobotIcon size={16} aria-hidden="true" />
        {m.bots.manage}
      </Button>
      <ModalOverlay isDismissable className={fullScreenOverlayClass}>
        <Modal className={widePlanesModalClass + " " + touchFullScreenClass}>
          <Dialog className={dialogClass}>
            <DialogHeading>{m.bots.heading}</DialogHeading>
            <BotsReauth>
              <BotsBody />
            </BotsReauth>
          </Dialog>
        </Modal>
      </ModalOverlay>
    </DialogTrigger>
  );
}

/** Asks for a fresh verification when a change to a bot needs one. */
function BotsReauth({ children }: { children: ReactNode }) {
  const security = useSecuritySettings();
  const transport = usePasskeyTransport();
  return (
    <ReauthProvider settings={security.settings} transport={transport}>
      {children}
    </ReauthProvider>
  );
}

function BotsBody() {
  const m = useMessages();
  const sync = useSync();
  const me = useMe();
  const bots = useOwnedBots();
  const [selected, setSelected] = useState<string | null>(null);
  const [token, setToken] = useState<{ botId: string; token: string } | null>(null);
  const [offers, setOffers] = useState<readonly BotTransfer[]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    sync.loadBots().catch((e: unknown) => {
      setError(problemText(e));
    });
    sync.loadBotTransfers().then(
      (all) => {
        setOffers(all.filter((offer) => offer.from.id === me?.id));
      },
      (e: unknown) => {
        setError(problemText(e));
      },
    );
  }, [sync, me?.id]);
  const current = bots.find((bot) => bot.id === selected) ?? bots[0];
  return (
    <div className="flex flex-col gap-4 md:flex-row">
      <div className="flex flex-col gap-4 md:w-60 md:shrink-0">
        {bots.length === 0 ? (
          <p className={planeClass + " text-sm text-ink-muted"}>{m.bots.none}</p>
        ) : (
          <ul aria-label={m.bots.heading} className={planeSurfaceClass + " flex flex-col gap-0.5"}>
            {bots.map((bot) => (
              <li key={bot.id}>
                <Button
                  aria-pressed={bot.id === current?.id}
                  onPress={() => {
                    setSelected(bot.id);
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2 py-1 text-start text-sm outline-none hover:bg-surface-hover pressed:bg-surface-hover focus-visible:ring-2 focus-visible:ring-accent/50 aria-pressed:bg-accent-soft aria-pressed:text-accent-strong"
                >
                  <Avatar name={displayNameOf(bot)} iconId={bot.icon} size="sm" />
                  <span className="min-w-0 flex-1 truncate">{displayNameOf(bot)}</span>
                </Button>
              </li>
            ))}
          </ul>
        )}
        <CreateBot
          onCreated={(bot, issued) => {
            setSelected(bot.id);
            setToken({ botId: bot.id, token: issued });
          }}
        />
        {error !== null && (
          <p role="alert" className="text-sm text-danger">
            {error}
          </p>
        )}
      </div>
      {current !== undefined && (
        <BotEditor
          key={current.id}
          bot={current}
          token={token?.botId === current.id ? token.token : null}
          onToken={(issued) => {
            setToken({ botId: current.id, token: issued });
          }}
          offer={offers.find((offer) => offer.bot.id === current.id) ?? null}
          onOffer={(offer) => {
            setOffers((all) => [
              ...all.filter((other) => other.bot.id !== current.id),
              ...(offer === null ? [] : [offer]),
            ]);
          }}
          onGone={() => {
            setSelected(null);
            setToken(null);
          }}
        />
      )}
    </div>
  );
}

function CreateBot({ onCreated }: { onCreated: (bot: User, token: string) => void }) {
  const m = useMessages();
  const limits = useLimits();
  const sync = useSync();
  const [name, setName] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        setPending(true);
        setError(null);
        sync.createBot(name.trim(), displayName.trim() === "" ? null : displayName.trim()).then(
          ({ bot, token }) => {
            setName("");
            setDisplayName("");
            setPending(false);
            onCreated(bot, token);
          },
          (e: unknown) => {
            setError(problemText(e));
            setPending(false);
          },
        );
      }}
      className={planeClass}
    >
      <h3 className="text-sm font-semibold text-ink-muted">{m.bots.create}</h3>
      <TextField
        value={name}
        onChange={setName}
        isRequired
        {...limitProp("maxLength", limits?.usernameChars)}
        className={fieldClass}
      >
        <Label className={labelClass}>{m.bots.nameLabel}</Label>
        <Input className={inputClass} />
      </TextField>
      <TextField
        value={displayName}
        onChange={setDisplayName}
        {...limitProp("maxLength", limits?.displayNameChars)}
        className={fieldClass}
      >
        <Label className={labelClass}>{m.bots.displayNameLabel}</Label>
        <Input className={inputClass} />
      </TextField>
      {error !== null && (
        <p role="alert" className="text-sm text-danger">
          {error}
        </p>
      )}
      <Button
        type="submit"
        isDisabled={pending || name.trim() === ""}
        className={primaryButtonClass + " flex items-center justify-center gap-1.5"}
      >
        <PlusIcon size={14} aria-hidden="true" />
        {pending ? m.bots.making : m.bots.make}
      </Button>
    </form>
  );
}

function BotEditor({
  bot,
  token,
  onToken,
  offer,
  onOffer,
  onGone,
}: {
  bot: User;
  token: string | null;
  onToken: (token: string) => void;
  /** The standing offer of this bot to someone, if there is one. */
  offer: BotTransfer | null;
  onOffer: (offer: BotTransfer | null) => void;
  onGone: () => void;
}) {
  const m = useMessages();
  const sync = useSync();
  const me = useMe();
  const withReauth = useReauth();
  const date = useDateFormat({ dateStyle: "medium", timeStyle: "short" });
  const name = displayNameOf(bot);
  const [suggested, setSuggested] = useState<ReadonlySet<Permission>>(new Set());
  const [confirming, setConfirming] = useState<"token" | "delete" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const link = botAddLink(
    bot.id,
    ALL_PERMISSIONS.filter((p) => suggested.has(p)),
  );
  const run = (action: Promise<unknown>, after?: () => void) => {
    setError(null);
    action.then(
      () => {
        setConfirming(null);
        after?.();
      },
      (e: unknown) => {
        setError(problemText(e));
      },
    );
  };
  return (
    <section aria-label={name} className={planeClass + " min-w-0 flex-1 self-start"}>
      <div className="flex items-center gap-3">
        <Avatar name={name} iconId={bot.icon} size="lg" />
        <div className="min-w-0">
          <div className="truncate text-base font-semibold">{name}</div>
          <div className="truncate text-sm text-ink-muted">@{bot.name}</div>
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <EditProfileDialog user={bot} bot triggerClassName={secondaryButtonClass} />
        <IconPicker onIcon={(iconId) => sync.updateBotProfile(bot.id, { icon: iconId })}>
          {(open, uploading) => (
            <Button onPress={open} isDisabled={uploading} className={secondaryButtonClass}>
              {m.profile.changeAvatar}
            </Button>
          )}
        </IconPicker>
        {bot.icon != null && (
          <Button
            onPress={() => {
              run(sync.updateBotProfile(bot.id, { icon: null }));
            }}
            className={secondaryButtonClass}
          >
            {m.profile.removeAvatar}
          </Button>
        )}
      </div>
      {token !== null && <TokenReveal name={name} token={token} />}
      <ChoiceCheckbox
        isSelected={bot.botPublic}
        onChange={(isPublic) => {
          run(sync.setBotPublic(bot.id, isPublic));
        }}
        label={m.bots.public}
        hint={m.bots.publicHint}
      />
      <section className="flex flex-col gap-2">
        <h3 className="text-sm font-semibold text-ink-muted">{m.bots.addLink}</h3>
        <CopyField label={m.bots.addLink} value={link} copyLabel={m.bots.copyLink} />
        <details className="text-sm">
          <summary className="cursor-pointer text-ink-muted">{m.bots.addLinkHint}</summary>
          <div className="pt-3">
            <PermissionChecklist
              value={suggested}
              onChange={setSuggested}
              held={EVERY_PERMISSION}
            />
          </div>
        </details>
      </section>
      {offer !== null && (
        <div className="flex flex-wrap items-center gap-2 text-sm">
          <span>
            {format(m.bots.offered, {
              name: displayNameOf(offer.to),
              date: date.format(new Date(offer.expiresAt)),
            })}
          </span>
          <Button
            onPress={() => {
              run(sync.endBotTransfer(bot.id), () => {
                onOffer(null);
              });
            }}
            className={secondaryButtonClass}
          >
            {m.bots.withdraw}
          </Button>
        </div>
      )}
      {confirming === "token" && <p className="text-sm">{m.bots.newTokenConfirm}</p>}
      {confirming === "delete" && (
        <p className="text-sm">{format(m.bots.deleteConfirm, { name })}</p>
      )}
      {error !== null && (
        <p role="alert" className="text-sm text-danger">
          {error}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <Button
          onPress={() => {
            if (confirming !== "token") {
              setConfirming("token");
              return;
            }
            run(
              withReauth(() => sync.rotateBotToken(bot.id)).then((issued) => {
                if (issued !== undefined) {
                  onToken(issued);
                }
              }),
            );
          }}
          className={confirming === "token" ? dangerButtonClass : secondaryButtonClass}
        >
          {m.bots.newToken}
        </Button>
        <PeoplePicker
          trigger={<Button className={secondaryButtonClass}>{m.bots.transfer}</Button>}
          heading={format(m.bots.transferHeading, { name })}
          confirmLabel={m.bots.transfer}
          pendingLabel={m.bots.transfer}
          above={<p className="text-sm text-ink-muted">{m.bots.transferHint}</p>}
          exclude={[bot.id, ...(me === null ? [] : [me.id])]}
          max={1}
          onConfirm={async ([owner]) => {
            if (owner !== undefined) {
              const made = await withReauth(() => sync.offerBotTransfer(bot.id, owner));
              if (made !== undefined) {
                onOffer(made);
              }
            }
          }}
        />
        <Button
          onPress={() => {
            if (confirming !== "delete") {
              setConfirming("delete");
              return;
            }
            run(sync.deleteBot(bot.id), onGone);
          }}
          className={
            (confirming === "delete" ? dangerButtonClass : secondaryButtonClass) +
            (confirming === "delete" ? "" : " text-danger")
          }
        >
          {m.bots.delete}
        </Button>
        <CopyIdButton id={bot.id} thing="bot" />
      </div>
    </section>
  );
}

/** A freshly issued token, shown this once, with a way to copy it. */
export function TokenReveal({ name, token }: { name: string; token: string }) {
  const m = useMessages();
  return (
    <section className="flex flex-col gap-2 rounded-md border border-accent/40 bg-accent-soft/40 p-3">
      <h3 className="text-sm font-semibold">{format(m.bots.tokenHeading, { name })}</h3>
      <p className="text-xs text-ink-muted">{m.bots.tokenHint}</p>
      <CopyField
        label={format(m.bots.tokenHeading, { name })}
        value={token}
        copyLabel={m.bots.copyToken}
      />
    </section>
  );
}

/** Text to copy, shown read-only beside the button that copies it. */
function CopyField({
  label,
  value,
  copyLabel,
}: {
  label: string;
  value: string;
  copyLabel: string;
}) {
  const m = useMessages();
  const button = useRef<HTMLButtonElement>(null);
  const [copied, setCopied] = useState(false);
  return (
    <div className="flex items-center gap-2">
      <input
        aria-label={label}
        readOnly
        value={value}
        onFocus={(event) => {
          event.currentTarget.select();
        }}
        className={inputClass + " min-w-0 flex-1 font-mono text-xs"}
      />
      <Button
        ref={button}
        onPress={() => {
          if (button.current !== null) {
            void copyText(value, button.current).then(setCopied);
          }
        }}
        className={secondaryButtonClass + " flex shrink-0 items-center gap-1.5"}
      >
        <CopyIcon size={14} aria-hidden="true" />
        {copied ? m.bots.copied : copyLabel}
      </Button>
    </div>
  );
}
