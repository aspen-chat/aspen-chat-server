import { ActingAs } from "@/features/accounts/ActingAs";
import {
  ApiProblemError,
  type Attachment,
  type AttachmentChange,
  type HeldMessage,
  type Reply,
  type ScheduledMessage,
} from "@aspen/protocol";
import {
  CameraIcon,
  ChartBarIcon,
  ClockIcon,
  FileIcon,
  ImageIcon,
  PaperclipIcon,
  PaperPlaneRightIcon,
  PlusIcon,
  SmileyIcon,
  VideoCameraIcon,
  XIcon,
  type Icon,
} from "@phosphor-icons/react";
import {
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
  type ChangeEvent,
  type ClipboardEvent,
  type KeyboardEvent,
} from "react";
import {
  Button,
  Menu,
  MenuItem,
  MenuTrigger,
  Popover,
  ProgressBar,
  TextArea,
  TextField,
} from "react-aria-components";
import { EmojiKeyboard } from "@/features/emoji/EmojiKeyboard";
import { useEmojiCompletion } from "@/features/emoji/useEmojiCompletion";
import { useEmoticons } from "@/features/emoji/useEmoticons";
import { useTagging } from "@/features/mentions/useTagging";
import { useCommandLine } from "@/features/commands/useCommandLine";
import {
  useBlockedDmPeer,
  useChannel,
  useChannelAccess,
  useHeldMessages,
  useMe,
  useSync,
  useSystemDmPeer,
  useUser,
} from "@/api/hooks";
import { describable, isImageType, isVideoType, pictureSrc } from "@/features/messages/images";
import {
  AttachmentDescriptionButton,
  pendingControlClass,
  SpoilerToggle,
} from "@/features/messages/AttachmentDescription";
import { HeldMessages } from "@/features/messages/HeldMessages";
import { ManaBar } from "@/features/messages/ManaBar";
import { TypingIndicator } from "@/features/messages/TypingIndicator";
import { CreatePollDialog, CreatePollModal } from "@/features/messages/CreatePollDialog";
import { ScheduleMessageModal } from "@/features/messages/ScheduleMessageDialog";
import { ScheduleBar } from "@/features/messages/ScheduleBar";
import { ScheduledStrip } from "@/features/messages/ScheduledMessages";
import { describeTimeProblem, timeProblem } from "@/features/messages/scheduleTimes";
import { encodeCustomEmoji } from "@/features/emoji/customEmoji";
import {
  decodePicked,
  NOTHING_WRITTEN,
  encodePicked,
  trimPicked,
  usePickedText,
  type PickedText,
} from "@/features/messages/picks";
import { useOnKeyboardDismissed } from "@/features/layout/dismissKeyboard";
import { MEDIUM_SCREEN, useMediaQuery, TOUCH_ONLY } from "@/features/layout/useMediaQuery";
import { Tooltip } from "@/features/layout/Tooltip";
import { useMessages } from "@/i18n/context";
import { format, type Messages } from "@/i18n/messages";
import { secondaryButtonClass } from "@/features/invites/dialog";
import { displayNameOf } from "@/features/users/profile";
import { measurePicture } from "@/features/media/measurePicture";
import { noteDraft, readDraft, writeDraft } from "@/features/messages/drafts";
import { useComposerTarget } from "@/features/messages/composerTargets";
import { ReplyBar } from "@/features/messages/ReplyBar";
import { messageLength } from "@/features/messages/messageLength";
import { useLimits } from "@/features/auth/deploymentProfile";
import { MessageLengthNote } from "@/features/messages/MessageLengthNote";
import { useDropReceiver } from "@/features/messages/dropZoneContext";
import { ImageGallery } from "@/features/messages/ImageGallery";
import { OnceOpen } from "@/features/layout/OnceOpen";
import { timestampedName, transferredContent } from "@/features/messages/transferredContent";
import { useKeyboardContent } from "@/api/keyboardContent";
import { isCameraDenied, useMediaChooser, type MediaSource } from "@/api/mediaBridge";

/** A file chosen for the next message, at whatever stage its upload has reached. */
interface Pending {
  key: number;
  name: string;
  mimeType: string;
  /**
   * What it shows, as the user described it here; the attachment's own record has it once it
   * has reached the server (`describe`).
   */
  description: string;
  /** Whether readers' apps are to cover it as a spoiler; the record has it as `description`. */
  spoiler: boolean;
  /** An object URL for the file's own bytes when it is an image, shown as a thumbnail. */
  thumbnail: string | null;
  state:
    /**
     * `upload` names it among the session's uploads (`AspenSync.uploads`), which say how far
     * it has come, once it has begun there.
     */
    | { kind: "uploading"; upload: string | null }
    | { kind: "ready"; attachment: Attachment }
    | { kind: "failed"; reason: string };
}

let nextKey = 1;

/** A file a message is sent before the arrival of: its key in the box, its upload, and the attachment reserved for it. */
interface Awaited {
  key: number;
  upload: string;
  id: string;
}

/** A file already on the server, as the box holds it for the next message. */
function pendingOf(attachment: Attachment): Pending {
  return {
    key: nextKey++,
    name: attachment.fileName,
    mimeType: attachment.mimeType,
    description: attachment.description ?? "",
    spoiler: attachment.spoiler ?? false,
    thumbnail: pictureSrc(attachment, "original") ?? null,
    state: { kind: "ready", attachment },
  };
}

/**
 * The type a paste too long for a message is attached as. Its charset is named, so a browser
 * opening it reads text in any script as written.
 */
const PASTED_TEXT_TYPE = "text/plain;charset=utf-8";

/** The system's screens for photos and videos the box offers, in the order it offers them. */
const MEDIA_SOURCES: readonly {
  source: MediaSource;
  Icon: Icon;
  label: (m: Messages) => string;
}[] = [
  { source: "photo", Icon: CameraIcon, label: (m) => m.takePhoto },
  { source: "video", Icon: VideoCameraIcon, label: (m) => m.recordVideo },
  { source: "library", Icon: ImageIcon, label: (m) => m.attachPhoto },
];

/** How long typing pauses before the draft is kept. */
const DRAFT_SAVE_DELAY_MS = 400;

const menuItemClass =
  "flex cursor-default items-center gap-2 rounded px-2 py-1.5 text-sm outline-none " +
  "focus:bg-surface-hover pointer-coarse:py-2.5";

/** The box's own buttons beside it, and the emoji keyboard's while the keyboard is open. */
const toolButtonShape =
  "composer-control shrink-0 rounded-md outline-none hover:bg-surface-hover pressed:bg-surface-hover " +
  "focus-visible:ring-2 focus-visible:ring-accent/50";
const toolButtonClass = toolButtonShape + " border-line text-ink-muted hover:text-ink";
const openToolButtonClass = toolButtonShape + " border-accent text-accent";

/**
 * The message box. Enter sends, Shift+Enter breaks a line. Files chosen with the attach button,
 * chosen or taken with the system's photo picker or camera in the mobile apps (`MEDIA_SOURCES`),
 * pasted, dropped on the box's pane (`DropZone`), or inserted by an Android keyboard upload at once
 * and are sent with the next message; a message may be files alone. A file that came without a name
 * (a screenshot pasted) is named for the moment it came (`timestampedName`). Pressing a picture's
 * thumbnail shows it whole, uploaded yet or not. A message sent while some files are still
 * uploading is sent all the same: the server holds it until each has arrived, the uploads going on
 * without the box (`AspenSync.uploads`), and it is shown not yet sent at the foot of the list
 * (`PendingMessages`), from where it may be taken back into the box. Text pasted or dropped that
 * would take the message past its length limit is attached as a text file instead. The schedule
 * control chooses a time (`ScheduleMessageModal`), shown in a bar over the box (`ScheduleBar`)
 * until the next message is sent, which then is scheduled for that time rather than posted; the
 * bar's X sends now after all, and the control opens the dialog on the time to change it. What is
 * scheduled here is counted above the box (`ScheduledStrip`), from where one may be taken back into
 * the box to be changed, its time with it. A message's Reply makes the next message a reply to it
 * (`replyIn`), shown in a bar over the box (`ReplyBar`) until it is sent, cancelled, or Escape is
 * pressed in the box. In a thread, `echoTarget` names the parent channel and a checkbox offers to
 * show the reply there too; it clears after each message. Only what the caller may do here is
 * offered: without sending (or, in a thread, sending in threads) the box gives way to a note saying
 * so, in a DM with someone the caller blocked, to a note offering to unblock them, and in the
 * system account's DM, to a note that its notices are not answered. Above it, a line kept for who
 * else is typing there (`TypingIndicator`), whether or not the caller may write. With
 * `startsThreadOf` it writes the first reply of a thread not made yet, which sending makes.
 */
export function Composer(props: ComposerProps) {
  return (
    <>
      {props.startsThreadOf === undefined && (
        <div className="relative">
          <ManaBar channelId={props.channelId} />
          <TypingIndicator channelId={props.channelId} />
        </div>
      )}
      <MessageBox {...props} />
    </>
  );
}

interface ComposerProps {
  channelId: string;
  placeholder: string;
  echoTarget?: string;
  /**
   * The message whose thread this box starts: `channelId` is then the channel the thread is
   * made in, whose permissions are the thread's, and sending the first reply makes the thread
   * (`AspenSync.replyInThread`). Until then no one is told the caller is typing, since there is
   * nowhere yet for them to be typing in, and polls wait for the thread.
   */
  startsThreadOf?: string;
}

function MessageBox({ channelId, placeholder, echoTarget, startsThreadOf }: ComposerProps) {
  const m = useMessages();
  const touchOnly = useMediaQuery(TOUCH_ONLY);
  const sync = useSync();
  const me = useMe();
  // What was written here and not sent, kept on this device (`drafts.ts`). The box is made
  // afresh for each channel, so it reads its own; a thread not made yet keeps its first reply
  // under the message it starts from, where a first reply dropped with its thread waits too
  // (`heldPlace`).
  const draftKey = startsThreadOf === undefined ? channelId : `thread-of:${startsThreadOf}`;
  const [saved] = useState(() => (me === null ? null : readDraft(me.id, draftKey)));
  // The box's text and the picks in it, which the completions below write through.
  const written = usePickedText({ text: saved?.text ?? "", picks: saved?.picks ?? [] });
  const draft = written.held.text;
  const [echo, setEcho] = useState(saved?.echo ?? false);
  const [reply, setReply] = useState<Reply | null>(saved?.reply ?? null);
  const [scheduledFor, setScheduledFor] = useState<Date | null>(
    saved?.scheduledFor === undefined ? null : new Date(saved.scheduledFor),
  );
  const [pending, setPending] = useState<Pending[]>(() =>
    (saved?.attachments ?? []).map(pendingOf),
  );
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A refusal shown here goes once the last of this place's held messages that failed is
  // dismissed, sent again or let go, so it does not outlive them; adjusted as it renders.
  const failures = useHeldMessages(draftKey).filter((entry) => entry.failure !== null).length;
  const [failuresSeen, setFailuresSeen] = useState(failures);
  if (failures !== failuresSeen) {
    setFailuresSeen(failures);
    if (failures === 0 && error !== null) {
      setError(null);
    }
  }
  const fileInput = useRef<HTMLInputElement>(null);
  // Changes made to a file before its upload had begun (its description, its spoiler mark), by
  // its key, for the upload to give the server as soon as it has.
  const changedEarly = useRef(new Map<number, AttachmentChange>());
  // Each file still on its way, by its key: its upload, and the attachment the server reserves
  // for it, which a message sent meanwhile names.
  const begun = useRef(new Map<number, Promise<{ upload: string; id: string }>>());
  // The uploads this box holds, each with the key of the file it is for: one that fails is
  // taken out of the session's, one sent with a message is the session's alone from then, and
  // the rest stop when the box goes.
  const boxUploads = useRef(new Map<string, number>());
  const uploads = useSyncExternalStore(sync.uploads.subscribe, sync.uploads.all);
  const channel = useChannel(channelId);
  // A thread's people are named as in the community of the channel it is in.
  const parentChannel = useChannel(channel?.parentChannel ?? "");
  const community = (channel?.parentChannel != null ? parentChannel : channel)?.community ?? null;
  const permissions = useChannelAccess(channelId);
  const limits = useLimits();
  const starting = startsThreadOf !== undefined;
  const mayPost =
    permissions.has(starting || channel?.ty === "thread" ? "sendInThreads" : "sendMessages") &&
    (!starting || permissions.has("startThreads"));
  const mayPoll = !starting && permissions.has("createPolls");
  const blockedPeer = useBlockedDmPeer(channelId);
  const systemPeer = useSystemDmPeer(channelId);
  const commands = useCommandLine({ channelId, draft, splice: written.splice });
  const wide = useMediaQuery(MEDIUM_SCREEN);
  const [polling, setPolling] = useState(false);
  const [scheduling, setScheduling] = useState(false);
  const tagging = useTagging({
    channelId,
    draft,
    splice: written.splice,
    off: commands.active,
  });
  const emoji = useEmojiCompletion({
    channelId,
    draft,
    splice: written.splice,
    off: commands.active,
  });
  const box = useRef<HTMLTextAreaElement>(null);
  const emoticons = useEmoticons({ written, box, off: commands.active });
  const [keyboard, setKeyboard] = useState(false);
  const keyboardId = useId();
  // On a touch screen the emoji keyboard stands in the phone's keyboard's place, and goes as
  // that one would when the keyboard is put away (a drag on the message list on iOS).
  useOnKeyboardDismissed(() => {
    if (touchOnly && keyboard) {
      setKeyboard(false);
    }
  });
  // The reader's focus goes to the box after the render that starts the reply, by when a menu
  // the Reply was chosen from has closed and given focus back where it was.
  const [replyAsked, setReplyAsked] = useState(0);
  useEffect(() => {
    if (replyAsked > 0) {
      box.current?.focus();
    }
  }, [replyAsked]);
  // A user's Mention, from their menu, puts their tag here and the reader's focus with it, and
  // a message's Reply makes what is written here a reply to it, tagging its author unless the
  // reader turns that off.
  useComposerTarget(channelId, mayPost && !starting, {
    insert: (text, target) => {
      tagging.insert(text, target, box.current);
      box.current?.focus();
    },
    reply: (messageId) => {
      setReply({ to: messageId, tag: true });
      setReplyAsked((asked) => asked + 1);
    },
    takeBack,
  });

  useDropReceiver(mayPost ? onDrop : null);
  useKeyboardContent(box, mayPost && permissions.has("attachFiles"), (file) => {
    upload([new File([file], nameFor(file), { type: file.type })]);
  });
  const media = useMediaChooser(
    (chosen) => {
      upload(
        chosen.map(({ file, named, takenAt }) =>
          named
            ? file
            : new File(
                [file],
                timestampedName(
                  isVideoType(file.type) ? m.capturedVideoStem : m.capturedPhotoStem,
                  file.type,
                  takenAt,
                ),
                { type: file.type },
              ),
        ),
      );
    },
    (problem) => {
      setError(isCameraDenied(problem) ? m.captureCameraDenied : m.mediaUnreadable);
    },
  );
  // A chooser is told how many it may take, which waits for the deployment's limits.
  const mediaOffered = MEDIA_SOURCES.filter(
    (source) =>
      permissions.has("attachFiles") && limits !== undefined && media.sources.has(source.source),
  );
  const chooseMedia = (source: MediaSource) => {
    if (limits !== undefined) {
      media.choose(source, Math.max(1, limits.messageAttachments - pending.length));
    }
  };

  // The draft is noted as it changes, kept a moment after, and kept at once when the box goes
  // (another channel, a notification opened) or the page is hidden or left.
  const keep = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (me === null) {
      keep.current = null;
      return;
    }
    const current = {
      text: draft,
      picks: written.held.picks,
      attachments: pending.flatMap((p) => (p.state.kind === "ready" ? [p.state.attachment] : [])),
      echo,
      ...(reply === null ? {} : { reply }),
      ...(scheduledFor === null ? {} : { scheduledFor: scheduledFor.getTime() }),
    };
    noteDraft(me.id, draftKey, current);
    keep.current = () => {
      writeDraft(me.id, draftKey, current);
    };
  });
  useEffect(() => {
    const timer = setTimeout(() => keep.current?.(), DRAFT_SAVE_DELAY_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [written.held, pending, echo, reply, scheduledFor]);
  useEffect(() => {
    const flush = () => keep.current?.();
    window.addEventListener("pagehide", flush);
    document.addEventListener("visibilitychange", flush);
    return () => {
      window.removeEventListener("pagehide", flush);
      document.removeEventListener("visibilitychange", flush);
      flush();
    };
  }, []);

  // Others hear the caller is typing as they write, and that they stopped once the box is
  // empty or gone. A draft the box opens with is not typing; only a change to it is.
  const typedDraft = useRef(draft);
  useEffect(() => {
    if (starting || draft === typedDraft.current) {
      return;
    }
    typedDraft.current = draft;
    if (draft.trim() === "") {
      sync.stopTyping(channelId);
    } else {
      sync.noteTyping(channelId);
    }
  }, [sync, channelId, draft, starting]);
  useEffect(
    () => () => {
      if (!starting) {
        sync.stopTyping(channelId);
      }
    },
    [sync, channelId, starting],
  );

  const uploading = pending.some((p) => p.state.kind === "uploading");
  const readyIds = pending.flatMap((p) =>
    p.state.kind === "ready" ? [p.state.attachment.id] : [],
  );
  /**
   * The draft as a message's text is sent: trimmed, each pick as its reference, and a custom
   * emoji's `:name:` typed by hand looked up among the community's.
   */
  const encode = (trimmed: PickedText) =>
    encodePicked(trimmed, (text) => encodeCustomEmoji(text, emoji.custom));
  // Counted as sent, tags and custom emoji written out as their references.
  const length = messageLength(encode(trimPicked(emoticons.outgoing(written.held))));
  const canSend =
    !sending &&
    (limits === undefined || length <= limits.messageChars) &&
    (draft.trim().length > 0 || readyIds.length > 0 || uploading);

  // The box's pictures, shown whole from their own bytes (or the server's, for a draft's files)
  // whether or not they have finished uploading, opening on `viewing`.
  const pictures = pending.flatMap((p) =>
    p.thumbnail === null
      ? []
      : [{ key: p.key, src: p.thumbnail, name: p.name, description: p.description || null }],
  );
  const [viewing, setViewing] = useState<number | null>(null);

  // Object URLs hold their file's bytes until revoked; release them once no chip shows them.
  const thumbnails = useRef(new Set<string>());
  useEffect(() => {
    const shown = new Set(pending.flatMap((p) => (p.thumbnail === null ? [] : [p.thumbnail])));
    for (const url of thumbnails.current) {
      if (!shown.has(url)) {
        URL.revokeObjectURL(url);
        thumbnails.current.delete(url);
      }
    }
  }, [pending]);
  useEffect(() => {
    const held = thumbnails.current;
    const sending = boxUploads.current;
    const session = sync.uploads;
    return () => {
      for (const url of held) {
        URL.revokeObjectURL(url);
      }
      held.clear();
      // A file still on its way for a box that is gone would arrive for no one.
      for (const upload of sending.keys()) {
        session.discard(upload);
      }
      sending.clear();
    };
  }, [sync]);

  /** How much of the file of `p` has reached storage, 0 to 1. */
  function sentOf(p: Pending): number {
    const upload = p.state.kind === "uploading" ? p.state.upload : null;
    const live = upload === null ? undefined : uploads.find((u) => u.key === upload);
    return live?.state.kind === "uploading" ? live.state.sent : 0;
  }

  function setState(key: number, state: Pending["state"]) {
    setPending((list) => list.map((p) => (p.key === key ? { ...p, state } : p)));
  }

  /**
   * Watches the upload of the file `key` to its end for the box: ready once it arrives, failed
   * (and taken out of the session's uploads, since the box sends none again) when it fails. A
   * file sent with a message meanwhile is no longer the box's, and is left to the session. One
   * `adopted` from a message taken back was described before the box held it, so its record
   * says what it shows and whether it is a spoiler; the file it was before it was sent watches
   * it no longer.
   */
  function follow(key: number, upload: string, adopted = false) {
    boxUploads.current.set(upload, key);
    const mine = () => boxUploads.current.get(upload) === key;
    const look = () => {
      if (!mine()) {
        stop();
        return;
      }
      const state = sync.uploads.get(upload)?.state;
      if (state?.kind === "failed") {
        stop();
        boxUploads.current.delete(upload);
        sync.uploads.discard(upload);
        setState(key, { kind: "failed", reason: state.reason ?? m.uploadUnreachable });
      }
    };
    const stop = sync.uploads.subscribe(look);
    // It may have failed already, while a message held it.
    look();
    sync.uploads.settled(upload).then(
      (attachment) => {
        stop();
        if (!mine()) {
          return;
        }
        boxUploads.current.delete(upload);
        setPending((list) =>
          list.map((p) =>
            p.key !== key
              ? p
              : {
                  ...p,
                  ...(adopted
                    ? {
                        description: attachment.description ?? "",
                        spoiler: attachment.spoiler ?? false,
                      }
                    : {}),
                  state: { kind: "ready", attachment },
                },
          ),
        );
      },
      () => {
        stop();
      },
    );
  }

  function attach(event: ChangeEvent<HTMLInputElement>) {
    const chosen = Array.from(event.target.files ?? []);
    event.target.value = "";
    upload(chosen);
  }

  /** The name for a file pasted, dropped, or inserted that came without one of its own. */
  function nameFor(file: File): string {
    const stem = isImageType(file.type) ? m.pastedImageStem : m.pastedFileStem;
    return timestampedName(stem, file.type, new Date());
  }

  /**
   * Attaches `files`, or says why they cannot be: the caller may not attach files here.
   * Answers whether they were taken.
   */
  function attachAll(files: File[]): boolean {
    if (!permissions.has("attachFiles")) {
      setError(m.attachingNotAllowed);
      return false;
    }
    upload(files);
    return true;
  }

  /**
   * Whether `text` written in place of `replaced` characters would take the message past the
   * deployment's `messageChars`, and so is to be attached as a file instead, so it can still be
   * sent whole. Where the caller may not attach files, or the message carries all it may, it is
   * written in and the length note says it is too long.
   */
  function attachesAsFile(text: string, replaced: string): boolean {
    return (
      text !== "" &&
      permissions.has("attachFiles") &&
      limits !== undefined &&
      pending.length < limits.messageAttachments &&
      length - messageLength(replaced) + messageLength(text) > limits.messageChars
    );
  }

  function textFile(text: string): File {
    return new File([text], m.pastedTextFileName, { type: PASTED_TEXT_TYPE });
  }

  /**
   * Takes all a paste carries that a message can: its files are attached, and its text is
   * written in where the reader is writing, as the box does itself, unless it goes as a file.
   * Where the files cannot be attached, the box writes in the clipboard's text as ever.
   */
  function onPaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    const { files, text } = transferredContent(event.clipboardData, nameFor);
    const { selectionStart, selectionEnd } = event.currentTarget;
    const asFile = attachesAsFile(text, draft.slice(selectionStart, selectionEnd));
    if (files.length === 0 && !asFile) {
      return;
    }
    if (!attachAll(asFile ? [...files, textFile(text)] : files)) {
      return;
    }
    // The clipboard's text is attached, or left out as only naming its files.
    if (asFile || text === "") {
      event.preventDefault();
    }
  }

  /** Writes `text` in over the box's selection, or at its end when it has none to go by. */
  function writeIn(text: string) {
    const element = box.current;
    const start = element?.selectionStart ?? draft.length;
    const end = element?.selectionEnd ?? draft.length;
    written.splice(start, end, text);
    const caret = start + text.length;
    requestAnimationFrame(() => {
      element?.focus();
      element?.setSelectionRange(caret, caret);
    });
  }

  /** Takes all a drop on the box's pane carries, as a paste would be taken. */
  function onDrop(data: DataTransfer) {
    const { files, text } = transferredContent(data, nameFor);
    const element = box.current;
    const replaced =
      element === null ? "" : draft.slice(element.selectionStart, element.selectionEnd);
    const asFile = attachesAsFile(text, replaced);
    if (files.length > 0 || asFile) {
      attachAll(asFile ? [...files, textFile(text)] : files);
    }
    if (!asFile && text !== "") {
      writeIn(text);
    }
  }

  function upload(chosen: File[]) {
    // The server takes at most `messageAttachments` in one message; files past that are not
    // uploaded.
    const most = limits?.messageAttachments ?? Infinity;
    const files = chosen.slice(0, Math.max(0, most - pending.length));
    if (files.length < chosen.length) {
      setError(format(m.tooManyAttachments, { max: most }));
    }
    for (const file of files) {
      const key = nextKey++;
      let thumbnail: string | null = null;
      if (isImageType(file.type)) {
        thumbnail = URL.createObjectURL(file);
        thumbnails.current.add(thumbnail);
      }
      setPending((list) => [
        ...list,
        {
          key,
          name: file.name,
          mimeType: file.type,
          description: "",
          spoiler: false,
          thumbnail,
          state: { kind: "uploading", upload: null },
        },
      ]);
      const started = measurePicture(file).then((size) => {
        const { key: upload } = sync.uploads.add(file, size);
        setState(key, { kind: "uploading", upload });
        follow(key, upload);
        const early = changedEarly.current.get(key);
        changedEarly.current.delete(key);
        if (early !== undefined) {
          // A change that fails to reach the server now is given again on sending.
          sync.uploads.change(upload, early).catch(() => undefined);
        }
        return sync.uploads.reserved(upload).then((id) => ({ upload, id }));
      });
      // Nobody may ask; a file that cannot be reserved shows as failed by its upload's state.
      started.catch(() => undefined);
      begun.current.set(key, started);
    }
  }

  /**
   * Keeps a change to a file (what it shows as the user described it, whether it is a spoiler),
   * and gives it to the server once the file is there; a file still uploading gives it when the
   * upload is done. A change the server refuses is said in `failed`, a template of `reason`.
   */
  function changeAttachment(
    key: number,
    local: { description: string } | { spoiler: boolean },
    failed: string,
  ) {
    const item = pending.find((p) => p.key === key);
    setPending((list) => list.map((p) => (p.key === key ? { ...p, ...local } : p)));
    const change: AttachmentChange =
      "description" in local ? { description: local.description || null } : local;
    const refused = (e: unknown) => {
      setError(format(failed, { reason: e instanceof ApiProblemError ? e.message : String(e) }));
    };
    if (item?.state.kind === "uploading" && item.state.upload !== null) {
      sync.uploads.change(item.state.upload, change).catch(refused);
      return;
    }
    if (item?.state.kind !== "ready") {
      changedEarly.current.set(key, { ...changedEarly.current.get(key), ...change });
      return;
    }
    sync.updateAttachment(item.state.attachment.id, change).then((attachment) => {
      setPending((list) =>
        list.map((p) =>
          p.key === key && p.state.kind === "ready"
            ? { ...p, state: { kind: "ready", attachment } }
            : p,
        ),
      );
    }, refused);
  }

  /**
   * The attachments the box's message names, in the order chosen: those ready, and those of
   * files still on their way (`awaiting`), which the server has reserved and the message waits
   * for. Rejects when one could not be reserved.
   */
  async function attachmentsToSend(): Promise<{ ids: string[]; awaiting: Awaited[] }> {
    const files = await Promise.all(
      pending.map(async (p) => {
        if (p.state.kind === "ready") {
          return { id: p.state.attachment.id, awaited: null };
        }
        const sending = p.state.kind === "failed" ? undefined : await begun.current.get(p.key);
        return sending === undefined
          ? null
          : { id: sending.id, awaited: { key: p.key, ...sending } };
      }),
    );
    return {
      ids: files.flatMap((file) => (file === null ? [] : [file.id])),
      awaiting: files.flatMap((file) => (file?.awaited == null ? [] : [file.awaited])),
    };
  }

  /**
   * Hands the uploads a message is sent before the end of over to the session, which sees
   * them through with no box holding them.
   */
  function handOver(awaiting: readonly Awaited[]) {
    for (const { upload } of awaiting) {
      boxUploads.current.delete(upload);
    }
    sync.uploads.detach(awaiting.map(({ upload }) => upload));
  }

  /**
   * Takes back the uploads handed over for a message the server then refused: each is the
   * box's again, as far as it has come since, one that arrived meanwhile among them.
   */
  function takeOver(awaiting: readonly Awaited[]) {
    sync.uploads.attach(awaiting.map(({ upload }) => upload));
    for (const { key, upload, id } of awaiting) {
      if (sync.uploads.get(upload) !== undefined) {
        follow(key, upload);
        continue;
      }
      const arrived = sync.store.attachment(id);
      setState(
        key,
        arrived === undefined
          ? { kind: "failed", reason: m.uploadUnreachable }
          : { kind: "ready", attachment: arrived },
      );
    }
  }

  async function send() {
    if (!canSend) {
      return;
    }
    setSending(true);
    setError(null);
    let handed: Awaited[] = [];
    let sent = false;
    try {
      const trimmed = trimPicked(emoticons.outgoing(written.held));
      const { text } = trimmed;
      // A line beginning with `/` is read against the commands here, which it may be sent
      // before they have been read.
      if (text.startsWith("/") && sync.store.commands(channelId) === undefined) {
        await sync.loadCommands(channelId).catch(() => undefined);
      }
      // Files still on their way go with the message all the same, named by the attachments
      // the server reserved for them: it holds the message until each has arrived.
      const { ids, awaiting } = uploading
        ? await attachmentsToSend()
        : { ids: readyIds, awaiting: [] };
      const awaitUploads = awaiting.length > 0;
      // Handed over before the message is sent, not once it has been: a box may be gone by
      // the time the server answers, as one that starts a thread is, and would stop the
      // uploads it still held.
      handOver(awaiting);
      handed = awaiting;
      if (scheduledFor !== null) {
        await schedule(trimmed, scheduledFor, ids, awaitUploads);
        sent = true;
        return;
      }
      await saveFileChanges();
      const prepared = commands.prepare(trimmed, ids);
      if (prepared.kind === "refused") {
        setError(prepared.reason);
        return;
      }
      const options = {
        echoToParent: echoTarget !== undefined && echo,
        awaitUploads,
        ...(reply === null ? {} : { reply }),
      };
      if (prepared.kind === "command") {
        // A command is checked against the channel it is invoked in, so a thread not made yet
        // is made for it first.
        const target =
          startsThreadOf === undefined ? channelId : (await sync.openThread(startsThreadOf)).id;
        await sync.invokeCommand(target, prepared.invocation, { awaitUploads });
      } else if (startsThreadOf !== undefined) {
        await sync.replyInThread(startsThreadOf, encode(trimmed), ids, options);
      } else {
        await sync.sendMessage(channelId, encode(trimmed), ids, options);
      }
      sent = true;
      clearBox();
    } catch (e) {
      setError(e instanceof ApiProblemError ? e.message : String(e));
    } finally {
      if (!sent) {
        takeOver(handed);
      }
      setSending(false);
    }
  }

  /**
   * Schedules `trimmed`, the box's trimmed draft, with its files `ids` for `at`, and empties the
   * box as sending it would. What cannot be scheduled is thrown for `send` to say, the bar
   * staying so the reader may change the message or the time: a reply also shown in the
   * thread's parent channel, a time no longer far enough ahead (the bar was set a while ago) or
   * too far, and a command, which is run when it is sent.
   */
  async function schedule(
    trimmed: PickedText,
    at: Date,
    ids: readonly string[],
    awaitUploads: boolean,
  ) {
    if (echoTarget !== undefined && echo) {
      throw new Error(format(m.scheduled.noEcho, { channel: echoTarget }));
    }
    const problem = timeProblem(at, new Date(), limits);
    if (problem !== null) {
      throw new Error(describeTimeProblem(m, problem));
    }
    const prepared = commands.prepare(trimmed, ids);
    if (prepared.kind !== "message") {
      throw new Error(prepared.kind === "refused" ? prepared.reason : m.scheduled.noCommands);
    }
    await saveFileChanges();
    await sync.scheduleMessage(channelId, encode(trimmed), ids, at, {
      awaitUploads,
      ...(reply === null ? {} : { reply }),
    });
    clearBox();
  }

  /**
   * Takes a scheduled message back into the box to be changed: it is deleted where it waited,
   * and its text, tags, files, what it replied to, and its time become what the box holds, so
   * sending schedules it again. A time that has passed or is about to (a failed one's, one
   * waiting for mana) is not kept: the message is then sent now or given a time. Refused while
   * the box holds something else, which this would replace.
   */
  async function edit(scheduledId: string) {
    if (draft.trim() !== "" || pending.length > 0) {
      throw new Error(m.scheduled.boxInUse);
    }
    const waiting = sync.store.scheduledMessage(scheduledId);
    const { scheduled, attachments } = await sync.unschedule(scheduledId);
    fill(scheduled, attachments, waiting?.attachments ?? []);
    const sendAt = new Date(scheduled.sendAt);
    setScheduledFor(timeProblem(sendAt, new Date(), limits) === null ? sendAt : null);
  }

  /**
   * Takes a message sent before its files had arrived back into the box (`takeBackIn`): it is
   * cancelled where the server held it, and its text, tags, files, and what it replied to
   * become what the box holds, the files still on their way going on as the box's own. One
   * scheduled keeps its time, as `edit` says. Refused while the box holds something else.
   */
  async function takeBack(waiting: HeldMessage | ScheduledMessage) {
    if ("sendAt" in waiting) {
      await edit(waiting.id);
      return;
    }
    if (draft.trim() !== "" || pending.length > 0) {
      throw new Error(m.scheduled.boxInUse);
    }
    await sync.cancelHeld(waiting.id);
    const arrived = waiting.attachments.flatMap((id) => sync.store.attachment(id) ?? []);
    fill(waiting, arrived, waiting.attachments);
    setEcho(waiting.echoToParent);
  }

  /**
   * Makes what the box holds the text, tags, files, and reply of `message`, which waited with
   * the server: `arrived` are the records of its files that are there, and those of `named`
   * still on their way here become the box's uploads again.
   */
  function fill(
    message: Pick<HeldMessage, "content" | "replyTo" | "tagReplied">,
    arrived: readonly Attachment[],
    named: readonly string[],
  ) {
    const roles = community === null ? [] : sync.store.roles(community);
    const custom = community === null ? [] : sync.store.customEmoji(community);
    written.set(
      decodePicked(message.content, {
        usernameOf: (id) => sync.store.user(id)?.name,
        roleNameOf: (id) => roles.find((role) => role.id === id)?.name,
        emojiNameOf: (id) => custom.find((e) => e.id.toLowerCase() === id.toLowerCase())?.name,
      }),
    );
    tagging.reset();
    const sending = named.flatMap((id) => {
      const upload = sync.uploads.byAttachment(id);
      return upload === undefined || arrived.some((a) => a.id === id) ? [] : [{ id, upload }];
    });
    sync.uploads.attach(sending.map(({ upload }) => upload.key));
    setPending([
      ...arrived.map(pendingOf),
      ...sending.map(({ id, upload }): Pending => {
        const key = nextKey++;
        let thumbnail: string | null = null;
        if (upload.file !== null && isImageType(upload.mimeType)) {
          thumbnail = URL.createObjectURL(upload.file);
          thumbnails.current.add(thumbnail);
        }
        begun.current.set(key, Promise.resolve({ upload: upload.key, id }));
        follow(key, upload.key, true);
        return {
          key,
          name: upload.name,
          mimeType: upload.mimeType,
          description: "",
          spoiler: false,
          thumbnail,
          state: { kind: "uploading", upload: upload.key },
        };
      }),
    ]);
    setEcho(false);
    setReply(
      message.replyTo == null ? null : { to: message.replyTo, tag: message.tagReplied ?? true },
    );
    setReplyAsked((asked) => asked + 1);
  }

  /**
   * Gives the server the changes to the box's files that have not reached it yet (one made just
   * as its upload ended, or one whose saving failed), before the message that carries them.
   */
  async function saveFileChanges() {
    await Promise.all(
      pending.flatMap((p) => {
        if (p.state.kind !== "ready") {
          return [];
        }
        const record = p.state.attachment;
        const described = p.description !== (record.description ?? "");
        const spoiled = p.spoiler !== (record.spoiler ?? false);
        return described || spoiled
          ? [
              sync.updateAttachment(record.id, {
                ...(described ? { description: p.description || null } : {}),
                ...(spoiled ? { spoiler: p.spoiler } : {}),
              }),
            ]
          : [];
      }),
    );
  }

  /** Empties the box once what it held is sent or scheduled, and forgets its draft. */
  function clearBox() {
    written.set(NOTHING_WRITTEN);
    tagging.reset();
    commands.reset();
    if (me !== null) {
      // A box that started a thread gives way to the thread's as soon as the thread is known,
      // perhaps before it draws again, so what it would keep on going is forgotten now.
      keep.current = null;
      writeDraft(me.id, draftKey, null);
    }
    setPending([]);
    setEcho(false);
    setReply(null);
    setScheduledFor(null);
  }

  /**
   * Puts the emoji keyboard away, and the focus back in the box, so writing goes on where it
   * left off (and a phone's own keyboard comes back).
   */
  function closeKeyboard() {
    setKeyboard(false);
    // The box is in view, above the emoji keyboard; left to it, WebKit scrolls the whole page to
    // show the box as the phone's keyboard comes, for a frame, before the page fits above it.
    box.current?.focus({ preventScroll: true });
  }

  /**
   * Opens the emoji keyboard or puts it away. Opened on a touch screen, it takes the place of
   * the phone's keyboard, so the box lets the focus go, and the phone's comes back when the
   * box is touched again (`onFocus`).
   */
  function toggleKeyboard() {
    if (keyboard) {
      closeKeyboard();
    } else {
      setKeyboard(true);
      if (touchOnly) {
        box.current?.blur();
      }
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (commands.onKeyDown(event) || tagging.onKeyDown(event) || emoji.onKeyDown(event)) {
      return;
    }
    if (event.key === "Escape" && keyboard) {
      event.preventDefault();
      setKeyboard(false);
      return;
    }
    if (event.key === "Escape" && reply !== null) {
      event.preventDefault();
      setReply(null);
      return;
    }
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing && !touchOnly) {
      event.preventDefault();
      void send();
    }
  }

  if (!mayPost) {
    if (systemPeer !== null) {
      return <SystemNote userId={systemPeer} />;
    }
    return (
      <>
        {/* What was scheduled here while the caller could post is still theirs to delete. */}
        {!starting && <ScheduledStrip channelId={channelId} standalone />}
        {blockedPeer === null ? (
          <p className="border-t border-line px-4 py-4 text-sm text-ink-muted">
            {m.cannotSendHere}
          </p>
        ) : (
          <BlockedNote userId={blockedPeer} />
        )}
      </>
    );
  }

  // The emoji keyboard is drawn beside the form, not in it: Enter in the picker's search
  // would send the message.
  const form = (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        // A dialog opened from the box is drawn elsewhere on the page but is the box's child
        // here, so its form's submit reaches this handler too; only the box's own sends.
        if (event.target === event.currentTarget) {
          void send();
        }
      }}
      className="composer-form flex flex-col gap-2 border-line px-4"
    >
      {!starting && <ScheduledStrip channelId={channelId} onEdit={edit} />}
      <HeldMessages place={draftKey} />
      {reply !== null && (
        <ReplyBar
          reply={reply}
          community={community}
          mayTag={permissions.has("mentionMembers")}
          onTag={(tag) => {
            setReply({ ...reply, tag });
          }}
          onCancel={() => {
            setReply(null);
            box.current?.focus();
          }}
        />
      )}
      {scheduledFor !== null && (
        <ScheduleBar
          at={scheduledFor}
          onCancel={() => {
            setScheduledFor(null);
            box.current?.focus();
          }}
        />
      )}
      {error !== null && (
        <p role="alert" className="text-sm text-danger">
          {error}
        </p>
      )}
      {pending.length > 0 && (
        <ul aria-label={m.pendingAttachmentsLabel} className="flex flex-wrap gap-2">
          {pending.map((p) => (
            <li
              key={p.key}
              className={
                "motion-grow flex items-center gap-2 rounded-md border p-1.5 text-sm " +
                (p.state.kind === "failed" ? "border-danger text-danger" : "border-line")
              }
            >
              {p.thumbnail !== null ? (
                <Button
                  aria-label={format(m.viewAttachment, { name: p.name })}
                  onPress={() => {
                    setViewing(pictures.findIndex((picture) => picture.key === p.key));
                  }}
                  className="shrink-0 rounded outline-none focus-visible:ring-2 focus-visible:ring-accent/50"
                >
                  <img
                    src={p.thumbnail}
                    alt=""
                    className={
                      "h-14 w-14 rounded object-cover bg-surface-sunken" +
                      (p.spoiler ? " blur-sm" : "")
                    }
                  />
                </Button>
              ) : (
                <FileIcon size={20} aria-hidden="true" className="text-ink-muted" />
              )}
              <span className="flex min-w-0 flex-col">
                <span className="max-w-40 truncate">{p.name}</span>
                {p.state.kind === "uploading" && (
                  <ProgressBar
                    aria-label={format(m.uploadingFile, { name: p.name })}
                    value={sentOf(p) * 100}
                    className="mt-1 w-full"
                  >
                    {({ percentage }) => (
                      <span className="block h-1 w-full overflow-hidden rounded-full bg-line">
                        <span
                          className="forced-fill block h-full rounded-full bg-accent transition-[width]"
                          style={{ width: `${String(percentage ?? 0)}%` }}
                        />
                      </span>
                    )}
                  </ProgressBar>
                )}
                {p.state.kind === "failed" && (
                  <span className="text-xs" title={p.state.reason}>
                    {m.uploadFailed}
                  </span>
                )}
              </span>
              <span className="flex flex-col items-center gap-0.5 self-stretch">
                <Button
                  aria-label={format(m.removeAttachment, { name: p.name })}
                  onPress={() => {
                    if (p.state.kind === "uploading" && p.state.upload !== null) {
                      boxUploads.current.delete(p.state.upload);
                      sync.uploads.discard(p.state.upload);
                    }
                    begun.current.delete(p.key);
                    setPending((list) => list.filter((other) => other.key !== p.key));
                  }}
                  className={pendingControlClass}
                >
                  <XIcon size={14} aria-hidden="true" />
                </Button>
                {p.state.kind !== "failed" && (
                  <>
                    <SpoilerToggle
                      name={p.name}
                      spoiler={p.spoiler}
                      onChange={(spoiler) => {
                        changeAttachment(p.key, { spoiler }, m.spoilerFailed);
                      }}
                    />
                    {describable(p.mimeType) && (
                      <AttachmentDescriptionButton
                        name={p.name}
                        picture={p.thumbnail}
                        description={p.description}
                        onSave={(description) => {
                          changeAttachment(p.key, { description }, m.describeFailed);
                        }}
                        className={pendingControlClass}
                      />
                    )}
                  </>
                )}
              </span>
            </li>
          ))}
        </ul>
      )}
      <OnceOpen isOpen={viewing !== null}>
        <ImageGallery
          pictures={pictures}
          initial={viewing ?? 0}
          isOpen={viewing !== null}
          onClose={() => {
            setViewing(null);
          }}
          // The caller's own pictures, which they marked themselves, are shown to them whole.
          isCovered={() => false}
          onReveal={() => undefined}
        />
      </OnceOpen>
      <div className="flex items-end gap-2">
        <input
          ref={fileInput}
          type="file"
          multiple
          hidden
          onChange={attach}
          aria-hidden="true"
          tabIndex={-1}
        />
        {wide ? (
          <>
            {mediaOffered.map(({ source, Icon, label }) => (
              <Tooltip key={source} text={label(m)}>
                <Button
                  aria-label={label(m)}
                  onPress={() => {
                    chooseMedia(source);
                  }}
                  className={toolButtonClass}
                >
                  <Icon size={20} aria-hidden="true" />
                </Button>
              </Tooltip>
            ))}
            {permissions.has("attachFiles") && (
              <Tooltip text={m.attachFile}>
                <Button
                  aria-label={m.attachFile}
                  onPress={() => fileInput.current?.click()}
                  className={toolButtonClass}
                >
                  <PaperclipIcon size={20} aria-hidden="true" />
                </Button>
              </Tooltip>
            )}
            {mayPoll && (
              <CreatePollDialog channelId={channelId} triggerClassName={toolButtonClass} />
            )}
            {!starting && (
              <Tooltip text={m.scheduled.open}>
                <Button
                  aria-label={m.scheduled.open}
                  onPress={() => {
                    setScheduling(true);
                  }}
                  className={toolButtonClass}
                >
                  <ClockIcon size={20} aria-hidden="true" />
                </Button>
              </Tooltip>
            )}
          </>
        ) : (
          (permissions.has("attachFiles") || mayPoll || !starting) && (
            // On a narrow screen the box's other controls share one button, leaving it room.
            <MenuTrigger>
              <Button aria-label={m.composerMore} className={toolButtonClass}>
                <PlusIcon size={20} aria-hidden="true" />
              </Button>
              <Popover className="rounded-md border border-line bg-surface-raised p-1 shadow-lg">
                <Menu
                  className="min-w-44 outline-none"
                  onAction={(key) => {
                    const offered = mediaOffered.find(({ source }) => source === key);
                    if (offered !== undefined) {
                      chooseMedia(offered.source);
                    } else if (key === "attach") {
                      fileInput.current?.click();
                    } else if (key === "poll") {
                      setPolling(true);
                    } else if (key === "schedule") {
                      setScheduling(true);
                    }
                  }}
                >
                  {mediaOffered.map(({ source, Icon, label }) => (
                    <MenuItem
                      key={source}
                      id={source}
                      textValue={label(m)}
                      className={menuItemClass}
                    >
                      <Icon size={18} aria-hidden="true" />
                      {label(m)}
                    </MenuItem>
                  ))}
                  {permissions.has("attachFiles") && (
                    <MenuItem id="attach" textValue={m.attachFile} className={menuItemClass}>
                      <PaperclipIcon size={18} aria-hidden="true" />
                      {m.attachFile}
                    </MenuItem>
                  )}
                  {mayPoll && (
                    <MenuItem id="poll" textValue={m.poll.open} className={menuItemClass}>
                      <ChartBarIcon size={18} aria-hidden="true" />
                      {m.poll.open}
                    </MenuItem>
                  )}
                  {!starting && (
                    <MenuItem id="schedule" textValue={m.scheduled.open} className={menuItemClass}>
                      <ClockIcon size={18} aria-hidden="true" />
                      {m.scheduled.open}
                    </MenuItem>
                  )}
                </Menu>
              </Popover>
              <CreatePollModal channelId={channelId} isOpen={polling} onOpenChange={setPolling} />
            </MenuTrigger>
          )
        )}
        <ScheduleMessageModal
          isOpen={scheduling}
          onOpenChange={setScheduling}
          {...(scheduledFor === null ? {} : { initial: scheduledFor })}
          onSchedule={setScheduledFor}
        />
        <TextField
          aria-label={m.messageLabel}
          value={draft}
          onChange={(next) => {
            emoticons.type(next, box.current?.selectionStart);
          }}
          className="message-text relative min-w-0 flex-1"
        >
          <p role="status" className="sr-only">
            {commands.active
              ? commands.announcement
              : emoji.open
                ? emoji.announcement
                : tagging.announcement}
          </p>
          {tagging.list}
          {emoji.list}
          {commands.list}
          <TextArea
            ref={box}
            {...tagging.boxProps}
            {...(emoji.open
              ? {
                  "aria-controls": emoji.listId,
                  "aria-activedescendant": `${emoji.listId}-${String(emoji.current)}`,
                }
              : {})}
            {...(commands.active ? commands.aria : {})}
            onSelect={(event) => {
              tagging.boxProps.onSelect(event);
              emoji.follow(event);
              commands.follow(event);
            }}
            onKeyUp={(event) => {
              tagging.boxProps.onKeyUp(event);
              emoji.follow(event);
              commands.follow(event);
            }}
            onClick={(event) => {
              tagging.boxProps.onClick(event);
              emoji.follow(event);
              commands.follow(event);
            }}
            onFocus={() => {
              if (touchOnly && keyboard) {
                setKeyboard(false);
              }
            }}
            aria-placeholder={placeholder}
            rows={1}
            onKeyDown={onKeyDown}
            onPaste={onPaste}
            className="message-box-text block max-h-40 w-full max-w-full min-w-0 resize-none wrap-anywhere rounded-md composer-box border-line bg-surface-raised px-3 outline-none field-sizing-content focus:border-accent focus:ring-2 focus:ring-accent/30"
          />
          {draft === "" && (
            // The box's own placeholder would wrap, and grow the box, where it is too long for
            // one line; this one is cut short with an ellipsis instead.
            <span
              aria-hidden="true"
              className="message-box-text pointer-events-none absolute inset-x-[13px] bottom-[calc(var(--composer-box-pad)+var(--composer-rule))] truncate text-ink-faint"
            >
              {placeholder}
            </span>
          )}
          <ActingAs />
        </TextField>
        <Tooltip text={m.emoji.insert}>
          <Button
            aria-label={m.emoji.insert}
            aria-expanded={keyboard}
            {...(keyboard ? { "aria-controls": keyboardId } : {})}
            onPress={toggleKeyboard}
            className={keyboard ? openToolButtonClass : toolButtonClass}
          >
            <SmileyIcon size={20} aria-hidden="true" />
          </Button>
        </Tooltip>
        <Tooltip text={scheduledFor === null ? m.send : m.scheduled.schedule}>
          <Button
            type="submit"
            aria-label={scheduledFor === null ? m.send : m.scheduled.schedule}
            isDisabled={!canSend}
            className="composer-control shrink-0 rounded-md border-transparent bg-accent text-accent-contrast outline-none hover:bg-accent-strong pressed:opacity-80 disabled:opacity-60 focus-visible:ring-2 focus-visible:ring-accent/50"
          >
            {scheduledFor === null ? (
              <PaperPlaneRightIcon size={20} aria-hidden="true" className="rtl:-scale-x-100" />
            ) : (
              <ClockIcon size={20} aria-hidden="true" />
            )}
          </Button>
        </Tooltip>
      </div>
      <MessageLengthNote length={length} max={limits?.messageChars} />
      {echoTarget !== undefined && permissions.has("sendMessages") && (
        <label className="mt-2 flex w-fit items-center gap-2 text-sm text-ink-muted">
          <input
            type="checkbox"
            checked={echo}
            onChange={(event) => {
              setEcho(event.target.checked);
            }}
            className="h-4 w-4 accent-accent"
          />
          {format(m.threads.echoToParent, { channel: echoTarget })}
        </label>
      )}
    </form>
  );
  return (
    <>
      {form}
      <EmojiKeyboard
        id={keyboardId}
        open={keyboard}
        communityId={emoji.communityId}
        onPick={(picked) => {
          emoji.insert(picked, box.current);
          // On a touch screen the box stays unfocused, so the phone's keyboard stays away.
          if (!touchOnly) {
            box.current?.focus();
          }
        }}
        onClose={closeKeyboard}
        docked
      />
    </>
  );
}

/** In place of the box in the system account's DM: its notices are read, not answered. */
function SystemNote({ userId }: { userId: string }) {
  const m = useMessages();
  const user = useUser(userId);
  const name = user === undefined ? m.unknownUser : displayNameOf(user);
  return (
    <p className="border-t border-line px-4 py-4 text-sm text-ink-muted">
      {format(m.system.readOnly, { name })}
    </p>
  );
}

/** In place of the box in a DM with someone the reader blocked: why, and a way to unblock. */
function BlockedNote({ userId }: { userId: string }) {
  const m = useMessages();
  const sync = useSync();
  const user = useUser(userId);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = user === undefined ? m.unknownUser : displayNameOf(user);
  return (
    <div className="flex flex-wrap items-center gap-3 border-t border-line px-4 py-3 text-sm text-ink-muted">
      <span className="min-w-0 flex-1">{format(m.blocking.dmBlocked, { name })}</span>
      <Button
        isDisabled={pending}
        onPress={() => {
          setPending(true);
          setError(null);
          sync.unblockUser(userId).catch((failure: unknown) => {
            setError(failure instanceof Error ? failure.message : String(failure));
            setPending(false);
          });
        }}
        className={secondaryButtonClass}
      >
        {m.blocking.unblock}
      </Button>
      {error !== null && (
        <p role="alert" className="w-full text-xs text-danger">
          {error}
        </p>
      )}
    </div>
  );
}
