import { CaretDownIcon } from "@phosphor-icons/react";
import { useEffect, useMemo, useState } from "react";
import {
  Button,
  Dialog,
  Label,
  ListBox,
  ListBoxItem,
  Modal,
  ModalOverlay,
  Popover,
  Select,
  SelectValue,
} from "react-aria-components";
import { useSync } from "@/api/hooks";
import { primaryButtonClass } from "@/features/auth/styles";
import {
  dialogClass,
  modalClass,
  optionClass,
  overlayClass,
  selectButtonClass,
  selectPopoverClass,
} from "@/features/invites/dialog";
import {
  applicationAudioShare,
  AUDIO_REFRESH_MS,
  audioTargetKey,
  captureChoice,
  gameCaptureShare,
  NO_AUDIO,
  refreshAudioChoice,
  sameAudioTargets,
  testPattern,
  type AudioChoice,
  type AudioKind,
  type AudioTarget,
  type CaptureCatalogue,
  type CaptureChoice,
  type GameCaptureBridge,
} from "@/features/voice/gameCapture";
import { DialogHeading } from "@/features/layout/DialogHeading";
import { ScreenShareError } from "@aspen/protocol";
import { useMessages } from "@/i18n/context";
import { format } from "@/i18n/messages";
import { RowsSkeleton } from "@/features/layout/ScreenSkeletons";
import { LoadingLabel } from "@/features/layout/Skeleton";

interface Option {
  readonly id: string;
  readonly label: string;
  readonly choice: CaptureChoice;
}

/**
 * What the desktop shell can share as a game. Where libobs captures games (Windows and macOS)
 * the dialog lists what its capture sources can be pointed at, windows on Windows and
 * applications on macOS, with a checkbox, on by default, to take their own sound too; choosing
 * one starts the capture. On Linux the picture comes from
 * the browser's screen share, whose picker is the system's, and the helper captures one
 * application's sound: the dialog lists the applications playing sound, and its button opens
 * the system picker for the picture. Choosing sound and picture separately is a limitation of
 * the Linux desktop portal, which only the app owning a window can raise and which reports
 * nothing about the application behind the window chosen. The list of applications is read
 * again every `AUDIO_REFRESH_MS` while the dialog is open, so one that starts or stops playing
 * meanwhile appears or goes. A development shell started with
 * `ASPEN_TEST_MEDIA` also offers that clip as a test pattern, for the drives that test capture
 * without a game.
 */
export function GameCaptureDialog({
  bridge,
  onClose,
}: {
  bridge: GameCaptureBridge;
  onClose: () => void;
}) {
  const m = useMessages();
  const sync = useSync();
  const [catalogue, setCatalogue] = useState<CaptureCatalogue | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  const [withAudio, setWithAudio] = useState(true);
  const [audioChoice, setAudioChoice] = useState<AudioChoice>({ key: NO_AUDIO, chosen: false });

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const apply = (loaded: CaptureCatalogue) => {
      const targets = loaded.applicationAudio?.targets ?? null;
      setCatalogue((current) =>
        current !== null && sameAudioTargets(current.applicationAudio?.targets ?? null, targets)
          ? current
          : loaded,
      );
      if (targets !== null) {
        setAudioChoice((choice) => refreshAudioChoice(choice, targets));
      }
    };
    // Only application audio (Linux) is listed again: the window lists elsewhere come from
    // probing libobs sources, which is too heavy to repeat twice a second.
    const refresh = () => {
      timer = setTimeout(() => {
        bridge.kinds().then(
          (loaded) => {
            if (!cancelled) {
              apply(loaded);
              refresh();
            }
          },
          () => {
            if (!cancelled) {
              refresh();
            }
          },
        );
      }, AUDIO_REFRESH_MS);
    };
    bridge.kinds().then(
      (loaded) => {
        if (cancelled) {
          return;
        }
        apply(loaded);
        if (loaded.applicationAudio !== null) {
          refresh();
        }
      },
      (failure: unknown) => {
        if (!cancelled) {
          setCatalogue({ kinds: [], applicationAudio: null, testMedia: null });
          setError(failure instanceof Error ? failure.message : String(failure));
        }
      },
    );
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [bridge]);

  const options = useMemo(
    () => (catalogue === null ? null : optionsFor(catalogue, m)),
    [catalogue, m],
  );
  const applicationAudio = catalogue?.applicationAudio ?? null;
  const applications = applicationAudio?.targets ?? null;
  const windowAudio = catalogue?.kinds.some((kind) => kind.audio !== null) ?? false;
  const noAudio =
    catalogue !== null && catalogue.kinds.length > 0 && !windowAudio && applicationAudio === null;

  const run = async (share: () => Promise<void>) => {
    setStarting(true);
    setError(null);
    try {
      await share();
      onClose();
    } catch (error) {
      // A screen the call could not share is its `shareError`, which `ShareProblem` shows under
      // the call bar (nothing for a declined picker); what the helper's own capture threw is
      // shown here.
      if (!(error instanceof ScreenShareError)) {
        setError(error instanceof Error ? error.message : String(error));
      }
      setStarting(false);
    }
  };

  const captureGame = (choice: CaptureChoice) =>
    run(() =>
      sync.voice.startExternalScreenShare(
        gameCaptureShare(bridge, choice, withAudio, () => {
          sync.voice.stopScreenShare();
        }),
      ),
    );

  const shareWithApplicationAudio = (kind: AudioKind, targets: readonly AudioTarget[]) => {
    const application = targets.find((target) => audioTargetKey(target) === audioChoice.key);
    // A game moves: its picture should keep its frame rate when bandwidth runs short.
    return run(() =>
      sync.voice.startScreenShare(
        application === undefined
          ? { contentHint: "motion" }
          : {
              contentHint: "motion",
              audio: applicationAudioShare(bridge, kind, application, () => {
                sync.voice.stopScreenShare();
              }),
            },
      ),
    );
  };

  return (
    <ModalOverlay
      isOpen
      onOpenChange={(open) => {
        if (!open) {
          onClose();
        }
      }}
      isDismissable
      className={overlayClass}
    >
      <Modal className={modalClass}>
        <Dialog className={dialogClass}>
          <DialogHeading>{m.voice.shareGameHeading}</DialogHeading>
          {catalogue === null && (
            <div>
              <LoadingLabel text={m.voice.shareGameLoading} />
              <RowsSkeleton count={4} />
            </div>
          )}
          {applicationAudio !== null && applications !== null && (
            <>
              <p className="text-sm text-ink-muted">{m.voice.shareGameTwoSteps}</p>
              <AudioSelect
                applications={applications}
                value={audioChoice.key}
                onChange={(key) => {
                  setAudioChoice({ key, chosen: true });
                }}
              />
              <Button
                isDisabled={starting}
                onPress={() => {
                  void shareWithApplicationAudio(applicationAudio, applications);
                }}
                className={primaryButtonClass}
              >
                {m.voice.shareGameChooseWindow}
              </Button>
            </>
          )}
          {options !== null && options.length > 0 && (
            <ListBox
              aria-label={m.voice.shareGameHeading}
              items={options}
              selectionMode="single"
              onAction={(key) => {
                const option = options.find((o) => o.id === key);
                if (option !== undefined && !starting) {
                  void captureGame(option.choice);
                }
              }}
              className="max-h-80 overflow-y-auto rounded-md border border-line"
            >
              {(option) => (
                <ListBoxItem
                  id={option.id}
                  textValue={option.label}
                  className="cursor-default px-3 py-2 text-sm outline-none focus:bg-surface-hover hover:bg-surface-hover"
                >
                  {option.label}
                </ListBoxItem>
              )}
            </ListBox>
          )}
          {options !== null && options.length === 0 && applicationAudio === null && (
            <p className="text-sm text-ink-muted">{m.voice.shareGameNone}</p>
          )}
          {windowAudio && (
            <label className="flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                checked={withAudio}
                onChange={(event) => {
                  setWithAudio(event.target.checked);
                }}
                className="h-4 w-4 accent-accent"
              />
              {m.voice.shareGameAudio}
            </label>
          )}
          {noAudio && <p className="text-xs text-ink-muted">{m.voice.shareGameNoAudio}</p>}
          {error !== null && (
            <p role="alert" className="text-sm text-danger">
              {error}
            </p>
          )}
        </Dialog>
      </Modal>
    </ModalOverlay>
  );
}

/** The applications playing sound, with "No audio", for the sharer to pick which to send. */
function AudioSelect({
  applications,
  value,
  onChange,
}: {
  applications: readonly AudioTarget[];
  value: string;
  onChange: (value: string) => void;
}) {
  const m = useMessages();
  const items = [
    { id: NO_AUDIO, label: m.voice.shareGameAudioNone },
    ...applications.map((application) => ({
      id: audioTargetKey(application),
      label: applicationLabel(application, m),
    })),
  ];
  return (
    <Select
      value={value}
      onChange={(key) => {
        onChange(String(key));
      }}
      className="flex flex-col gap-1"
    >
      <Label className="text-sm font-medium">{m.voice.shareGameAudioLabel}</Label>
      <Button className={selectButtonClass}>
        <SelectValue className="truncate" />
        <CaretDownIcon size={14} aria-hidden="true" className="shrink-0 text-ink-faint" />
      </Button>
      <Popover className={selectPopoverClass}>
        <ListBox items={items}>
          {(item) => (
            <ListBoxItem id={item.id} textValue={item.label} className={optionClass}>
              {item.label}
            </ListBoxItem>
          )}
        </ListBox>
      </Popover>
      {applications.length === 0 && (
        <p className="text-xs text-ink-muted">{m.voice.shareGameAudioNobody}</p>
      )}
    </Select>
  );
}

function applicationLabel(application: AudioTarget, m: ReturnType<typeof useMessages>): string {
  const name = application.name.trim();
  if (name !== "") {
    return name;
  }
  if (application.pid !== null) {
    return format(m.voice.shareGameAudioProcess, { pid: String(application.pid) });
  }
  return m.voice.shareGameAudioUnknown;
}

/**
 * One option per window: the helper lists its kinds best first (`KINDS` in its
 * `obs/capture.rs`), and a window two kinds can capture (a game, which Windows's game capture
 * and window capture both list) is offered by the first, whose capture falls back on the
 * other's where it must. A window is known by its target's value, which the kinds share.
 */
function optionsFor(catalogue: CaptureCatalogue, m: ReturnType<typeof useMessages>): Option[] {
  const options: Option[] = [];
  const offered = new Set<string>();
  for (const kind of catalogue.kinds) {
    for (const target of kind.targets) {
      if (offered.has(target.value)) {
        continue;
      }
      offered.add(target.value);
      options.push({
        id: `${kind.kind}:${target.value}`,
        label: target.name,
        choice: captureChoice(kind, target),
      });
    }
  }
  if (catalogue.testMedia !== null) {
    options.push({
      id: "test-pattern",
      label: m.voice.shareGameTestPattern,
      choice: testPattern(catalogue.testMedia),
    });
  }
  return options;
}
