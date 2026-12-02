/**
 * The page `scripts/check_calls.py` opens in real browsers: a voice call made by this package's
 * own `VoiceCall`, `AspenClient`, and `browserVoiceMedia`, as the app makes one, driven through
 * `window.aspenCall` by `drive.ts` and reporting what the browser's peer connection measured.
 * The deployment under test serves it as its web client, so it is at the API server's origin.
 */

import {
  AspenClient,
  DEFAULT_DEVICE,
  MemorySessionStore,
  VoiceCall,
  allowLoopbackPlainText,
  browserVoiceMedia,
  type CallConnection,
  type RemoteScreen,
  type Session,
  type TransferMode,
  type VoiceCallState,
} from "../src";

/** What each received or sent stream of the call measured, by its media section. */
export interface StreamReport {
  readonly mid: string | null;
  readonly kind: string;
  readonly direction: "inbound" | "outbound";
  readonly packets: number;
  readonly bytes: number;
  readonly lost: number;
  readonly framesDecoded: number;
  readonly samples: number;
  readonly concealed: number;
  /** The codec as negotiated: its MIME type and format parameters. */
  readonly codec: string;
}

/** A media section of the server's description. */
export interface SectionReport {
  readonly mid: string | null;
  readonly kind: string;
  readonly direction: "sendrecv" | "sendonly" | "recvonly" | "inactive";
  readonly stream: string | null;
  readonly ssrcs: readonly number[];
}

/** The call's files as the page sees them (`VoiceCallState.files`), less what a browser alone holds. */
export interface FilesReport {
  readonly offers: readonly {
    readonly id: string;
    readonly from: string;
    readonly name: string;
    readonly size: number;
    readonly allowDirect: boolean;
    readonly own: boolean;
  }[];
  readonly transfers: readonly {
    readonly offer: string;
    readonly peer: string;
    readonly role: "sender" | "receiver";
    readonly mode: TransferMode;
    readonly name: string;
    readonly size: number;
    readonly bytes: number;
    readonly status: string;
    readonly route: string | null;
    readonly endedBy: string | null;
  }[];
  readonly relayMbps: number | null;
}

export interface CallReport {
  readonly status: VoiceCallState["status"];
  readonly error: string | null;
  readonly connection: string | null;
  readonly cameras: readonly string[];
  readonly screens: readonly string[];
  readonly sharing: boolean;
  /** The others the voice server says are on hold (`VoiceCallState.onHold`). */
  readonly onHold: readonly string[];
  /** The media sections the server's description has, idle ones among them. */
  readonly sections: readonly SectionReport[];
  /** The media sections of the browser's own answer, as it last applied one. */
  readonly answered: readonly SectionReport[];
  /** The extensions the latest signalling socket negotiated (`WebSocket.extensions`). */
  readonly signalling: string | null;
  readonly streams: readonly StreamReport[];
}

/**
 * How far apart a stream's sound and picture play, in milliseconds of the sender's clock, while
 * its picture is held back by `delayMs`: the picture's playout estimate less the sound's, read
 * every half second, `null` while the browser has no estimate for both, which it makes only for
 * tracks it synchronises.
 */
export interface SyncReport {
  readonly stream: string;
  readonly audioMid: string | null;
  readonly videoMid: string | null;
  readonly offsets: readonly (number | null)[];
  /** Each side's SSRC as last measured, and how many sender reports the browser had for it. */
  readonly sides: Readonly<Record<"audio" | "video", { ssrc: number; reports: number } | null>>;
  /** Where each side's delay went over the last half second measured. */
  readonly delays: Readonly<Record<"audio" | "video", DelayReport | null>>;
}

/**
 * A received track's delays in milliseconds, averaged over an interval: what its jitter buffer
 * held each sample or frame, what it aimed to hold (the synchronised target among what it
 * weighs), and for sound what the output device added after it (`media-playout`, where the
 * browser reports one). `null` where the browser emitted nothing to average over.
 */
export interface DelayReport {
  readonly jitterBuffer: number | null;
  readonly target: number | null;
  readonly playout: number | null;
}

/**
 * What a frame of someone's camera or screen, as the browser plays it, looks like: its size,
 * the mean of its pixels' brightness (0 to 255), and the widest spread among its channels, which
 * a picture with anything in it has and a black or blank one lacks.
 */
export interface CameraSample {
  readonly width: number;
  readonly height: number;
  readonly brightness: number;
  readonly spread: number;
}

declare global {
  interface Window {
    aspenCall?: {
      join(session: Session, channel: string): Promise<void>;
      startCamera(): Promise<void>;
      startScreenShare(): Promise<void>;
      stopCamera(): void;
      stopScreenShare(): void;
      showVideo(): void;
      setMuted(muted: boolean): void;
      soundOutput(): Promise<AudioContextState | "timedOut">;
      report(): Promise<CallReport>;
      loudness(): Promise<number>;
      cameraSample(user: string): Promise<CameraSample | null>;
      screenSample(user: string): Promise<CameraSample | null>;
      sync(streams: readonly string[], delayMs: number, seconds: number): Promise<SyncReport[]>;
      /**
       * The reference the call's sync is judged against (`drive.ts`, Sync): this browser's
       * microphone and then camera sent straight to another page, whose browser measures them as
       * `sync` does, so the call's streams are judged against the same sending and receiving
       * browsers without the server. It is opened when the call is joined and kept until the call
       * is left, its microphone first and its camera joining the same stream when the call's
       * camera starts, and starting again when it does, because a browser's sync drifts over a
       * stream's life and starts afresh on a new SSRC: see `drive.ts`.
       * Each description carries every candidate, so nothing else is exchanged.
       *
       * Sending: `referenceOffer`, then `referenceAddCamera` and `referenceRestartCamera`, each
       * offer answered by the receiving page's `referenceAnswer` and taken by `referenceAccept`.
       */
      referenceOffer(): Promise<RTCSessionDescriptionInit>;
      referenceAddCamera(): Promise<RTCSessionDescriptionInit>;
      /**
       * A new camera on a sender of its own, in the stream the microphone is in, the old one's
       * stopped: as the call's camera starting again arrives on a new SSRC, so the receiving
       * browser synchronizes it with the microphone from the start again. The old one is
       * stopped rather than left inactive because libwebrtc synchronizes only the first picture
       * it receives in a stream, which an inactive section's would stay.
       */
      referenceRestartCamera(): Promise<RTCSessionDescriptionInit>;
      referenceAnswer(offer: RTCSessionDescriptionInit): Promise<RTCSessionDescriptionInit>;
      referenceAccept(answer: RTCSessionDescriptionInit): Promise<void>;
      referenceMeasure(delayMs: number, seconds: number): Promise<SyncReport>;
      referenceStop(): void;
      /**
       * Offers `size` bytes of `pattern` as `name`, for a minute; the offer's id and the SHA-256
       * of what was offered, as hex.
       */
      offerFile(
        name: string,
        size: number,
        allowDirect: boolean,
      ): Promise<{ offer: string; sha256: string }>;
      files(): FilesReport;
      /** Accepts `offer` in `mode`, holding the file in memory for `receivedHash`. */
      acceptOffer(offer: string, mode: TransferMode): void;
      /** The SHA-256 of the file received from `peer` for `offer`, as hex, once it has all arrived. */
      receivedHash(offer: string, peer: string): Promise<string | null>;
      leave(): void;
    };
  }
}

/** Bytes that are not all alike, so a chunk out of place would show; the phones' tests write the same. */
function pattern(size: number): Uint8Array<ArrayBuffer> {
  return new Uint8Array(new ArrayBuffer(size)).map((_, i) => i % 251);
}

async function sha256(bytes: ArrayBuffer | Uint8Array<ArrayBuffer>): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

allowLoopbackPlainText(true);
const media = browserVoiceMedia();
let connection: CallConnection | null = null;
const createConnection = media.createConnection.bind(media);
media.createConnection = async () => {
  connection = await createConnection();
  return connection;
};
let call: VoiceCall | null = null;

/** The call's signalling sockets, the latest last, so a report can say what each negotiated. */
const sockets: WebSocket[] = [];
class RecordedSocket extends WebSocket {
  constructor(url: string | URL, protocols?: string | string[]) {
    super(url, protocols);
    sockets.push(this);
  }
}

function number(value: unknown): number {
  return typeof value === "number" ? value : 0;
}

/**
 * The reference between two pages (`window.aspenCall.referenceOffer` and the rest), on whichever
 * side of it this page is: the sender keeps its tracks and the stream they share.
 */
let reference: {
  pc: RTCPeerConnection;
  tracks: MediaStreamTrack[];
  stream: MediaStream | null;
  media: ReturnType<typeof browserVoiceMedia>;
} | null = null;

/** Once `pc` has gathered every candidate it will, so its local description carries them all. */
async function gathered(pc: RTCPeerConnection): Promise<RTCSessionDescriptionInit> {
  if (pc.iceGatheringState !== "complete") {
    await new Promise<void>((resolve) => {
      pc.addEventListener("icegatheringstatechange", () => {
        if (pc.iceGatheringState === "complete") {
          resolve();
        }
      });
    });
  }
  const local = pc.localDescription;
  if (local === null) {
    throw new Error("no local description");
  }
  return local.toJSON();
}

const NO_SIDES: SyncReport["sides"] = { audio: null, video: null };
const NO_DELAYS: SyncReport["delays"] = { audio: null, video: null };

/** The cumulative counters a `DelayReport` is averaged from, as one `getStats` read them. */
interface DelayCounters {
  readonly jitterBuffer: number;
  readonly target: number;
  readonly emitted: number;
  readonly playout: number;
  readonly played: number;
}

/** Milliseconds per item of what `total` (in seconds) rose by while `count` rose, if it did. */
function average(total: number, count: number): number | null {
  return count > 0 ? Math.round((total / count) * 1000) : null;
}

function delaysBetween(before: DelayCounters | undefined, after: DelayCounters | undefined) {
  if (before === undefined || after === undefined) {
    return null;
  }
  const emitted = after.emitted - before.emitted;
  return {
    jitterBuffer: average(after.jitterBuffer - before.jitterBuffer, emitted),
    target: average(after.target - before.target, emitted),
    playout: average(after.playout - before.playout, after.played - before.played),
  };
}

/**
 * The media sections of the remote description, as the server described them: SDP's `m=` lines
 * begin sections, whose `a=mid`, direction, `a=msid`, and `a=ssrc` attributes say which each is,
 * whether it carries anything, the stream it belongs to, and the SSRCs it is sent on.
 */
function remoteSections(): SectionReport[] {
  return sectionsOf(connection instanceof RTCPeerConnection ? connection.remoteDescription : null);
}

/** The media sections of a description, as `remoteSections` reads them. */
function sectionsOf(description: RTCSessionDescription | null): SectionReport[] {
  const sdp = description?.sdp ?? "";
  return sdp
    .split(/\r?\nm=/)
    .slice(1)
    .map((section) => {
      const lines = section.split(/\r?\n/);
      const attribute = (name: string) =>
        lines.find((line) => line.startsWith(`a=${name}:`))?.slice(name.length + 3);
      const ssrcs = new Set(
        lines
          .filter((line) => line.startsWith("a=ssrc:"))
          .map((line) => Number(line.slice("a=ssrc:".length).split(" ")[0])),
      );
      return {
        mid: attribute("mid") ?? null,
        kind: lines[0]?.split(" ")[0] ?? "",
        direction: DIRECTIONS.find((direction) => lines.includes(`a=${direction}`)) ?? "sendrecv",
        stream: attribute("msid")?.split(" ")[0] ?? null,
        ssrcs: [...ssrcs],
      };
    });
}

const DIRECTIONS = ["sendrecv", "sendonly", "recvonly", "inactive"] as const;

async function streams(): Promise<StreamReport[]> {
  if (!(connection instanceof RTCPeerConnection)) {
    return [];
  }
  const stats = await connection.getStats();
  const codecs = new Map<string, string>();
  stats.forEach((entry: Record<string, unknown>) => {
    if (entry.type === "codec") {
      const fmtp = typeof entry.sdpFmtpLine === "string" ? entry.sdpFmtpLine : "";
      codecs.set(String(entry.id), `${String(entry.mimeType)} ${fmtp}`);
    }
  });
  const reports: StreamReport[] = [];
  stats.forEach((entry: Record<string, unknown>) => {
    if (entry.type !== "inbound-rtp" && entry.type !== "outbound-rtp") {
      return;
    }
    const inbound = entry.type === "inbound-rtp";
    reports.push({
      mid: typeof entry.mid === "string" ? entry.mid : null,
      kind: String(entry.kind),
      direction: inbound ? "inbound" : "outbound",
      packets: number(inbound ? entry.packetsReceived : entry.packetsSent),
      bytes: number(inbound ? entry.bytesReceived : entry.bytesSent),
      lost: number(entry.packetsLost),
      framesDecoded: number(entry.framesDecoded),
      samples: number(entry.totalSamplesReceived),
      concealed: number(entry.concealedSamples),
      codec: codecs.get(String(entry.codecId)) ?? "",
    });
  });
  return reports;
}

/** A stream to measure: its sound's and its picture's sections, and the picture's receiver. */
interface Pair {
  readonly stream: string;
  readonly audioMid: string;
  readonly videoMid: string;
  readonly video: RTCRtpReceiver;
}

/**
 * Holds the picture of each pair back by `delayMs` and reads, every half second for `seconds`,
 * how far its sound and picture play apart. A browser that synchronises them delays the sound
 * to match, closing the gap over tens of seconds; one that does not leaves it `delayMs` ahead,
 * and reports no estimate.
 */
async function measure(
  pc: RTCPeerConnection,
  pairs: readonly Pair[],
  delayMs: number,
  seconds: number,
): Promise<SyncReport[]> {
  const measured = pairs.map((pair) => ({
    pair,
    offsets: [] as (number | null)[],
    sides: NO_SIDES,
    delays: NO_DELAYS,
  }));
  for (const { video } of pairs) {
    video.jitterBufferTarget = delayMs;
  }
  let counted = new Map<string, DelayCounters>();
  try {
    for (let i = 0; i < seconds * 2; i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 500));
      const playout = new Map<string, number>();
      const ssrcs = new Map<string, number>();
      const reports = new Map<number, number>();
      const stats = await pc.getStats();
      const counters = new Map<string, DelayCounters>();
      stats.forEach((entry: Record<string, unknown>) => {
        if (entry.type === "inbound-rtp") {
          ssrcs.set(String(entry.mid), number(entry.ssrc));
          const device: Record<string, unknown> | undefined =
            typeof entry.playoutId === "string"
              ? (stats.get(entry.playoutId) as Record<string, unknown> | undefined)
              : undefined;
          counters.set(String(entry.mid), {
            jitterBuffer: number(entry.jitterBufferDelay),
            target: number(entry.jitterBufferTargetDelay),
            emitted: number(entry.jitterBufferEmittedCount),
            playout: number(device?.totalPlayoutDelay),
            played: number(device?.totalSamplesCount),
          });
          if (typeof entry.estimatedPlayoutTimestamp === "number") {
            playout.set(String(entry.mid), entry.estimatedPlayoutTimestamp);
          }
        } else if (entry.type === "remote-outbound-rtp") {
          reports.set(number(entry.ssrc), number(entry.reportsSent));
        }
      });
      const side = (mid: string) => {
        const ssrc = ssrcs.get(mid);
        return ssrc === undefined ? null : { ssrc, reports: reports.get(ssrc) ?? 0 };
      };
      for (const m of measured) {
        const { audioMid, videoMid } = m.pair;
        m.sides = { audio: side(audioMid), video: side(videoMid) };
        m.delays = {
          audio: delaysBetween(counted.get(audioMid), counters.get(audioMid)),
          video: delaysBetween(counted.get(videoMid), counters.get(videoMid)),
        };
        const audio = playout.get(audioMid);
        const picture = playout.get(videoMid);
        m.offsets.push(audio === undefined || picture === undefined ? null : picture - audio);
      }
      counted = counters;
    }
  } finally {
    for (const { video } of pairs) {
      video.jitterBufferTarget = null;
    }
  }
  return measured.map(({ pair, offsets, sides, delays }) => ({
    stream: pair.stream,
    audioMid: pair.audioMid,
    videoMid: pair.videoMid,
    offsets,
    sides,
    delays,
  }));
}

/** A frame of `shown`'s picture as the browser plays it (`CameraSample`), or `null`. */
async function sample(shown: RemoteScreen | undefined): Promise<CameraSample | null> {
  if (shown?.video.kind !== "track") {
    return null;
  }
  const video = document.createElement("video");
  video.muted = true;
  video.playsInline = true;
  video.srcObject = new MediaStream([shown.video.track]);
  document.body.append(video);
  try {
    await video.play();
    const painted = await new Promise<boolean>((resolve) => {
      const timeout = setTimeout(() => {
        resolve(false);
      }, 2000);
      // The second frame, so the first paint's black is never read.
      video.requestVideoFrameCallback(() => {
        video.requestVideoFrameCallback(() => {
          clearTimeout(timeout);
          resolve(true);
        });
      });
    });
    if (!painted || video.videoWidth === 0) {
      return null;
    }
    const canvas = document.createElement("canvas");
    canvas.width = video.videoWidth;
    canvas.height = video.videoHeight;
    const context = canvas.getContext("2d");
    if (context === null) {
      return null;
    }
    context.drawImage(video, 0, 0);
    const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
    let sum = 0;
    let spread = 0;
    for (let at = 0; at < pixels.length; at += 4) {
      const r = pixels[at] ?? 0;
      const g = pixels[at + 1] ?? 0;
      const b = pixels[at + 2] ?? 0;
      sum += (r + g + b) / 3;
      spread = Math.max(spread, Math.abs(r - g), Math.abs(g - b), Math.abs(r - b));
    }
    return {
      width: canvas.width,
      height: canvas.height,
      brightness: sum / (pixels.length / 4),
      spread,
    };
  } finally {
    video.srcObject = null;
    video.remove();
  }
}

window.aspenCall = {
  async join(session, channel) {
    const sessionStore = new MemorySessionStore();
    sessionStore.save(session);
    const client = new AspenClient({ baseUrl: location.origin, sessionStore });
    call = new VoiceCall({ client, media, WebSocket: RecordedSocket });
    await call.join(channel);
  },
  async startCamera() {
    await call?.startCamera();
  },
  async startScreenShare() {
    await call?.startScreenShare();
  },
  stopCamera() {
    call?.stopCamera();
  },
  stopScreenShare() {
    call?.stopScreenShare();
  },
  showVideo() {
    call?.showVideo();
  },
  setMuted(muted) {
    call?.setMuted(muted);
  },
  /**
   * Whether this browser can play sound at all: the state an `AudioContext` reaches, `running`
   * where it can. Firefox opens a sound device for every audio graph, its fake microphone's
   * among them, and with no sound server to open one on, its contexts stay `suspended` (and
   * `resume` never settles) and its fake microphone records silence. Opening one on PulseAudio
   * takes Firefox up to about two seconds.
   */
  async soundOutput() {
    const context = new AudioContext();
    try {
      return await Promise.race([
        context.resume().then(() => context.state),
        new Promise<"timedOut">((resolve) => {
          setTimeout(() => {
            resolve("timedOut");
          }, 10_000);
        }),
      ]);
    } finally {
      void context.close();
    }
  },
  /**
   * The loudest sample the audio slots carried over a second, read off their tracks. The
   * browser's own `audioLevel` and `totalAudioEnergy` are measured where it plays a track, and
   * Chromium reads them after the muted element the call keeps each track playing in, so they
   * are zero however loud the sound.
   */
  async loudness() {
    if (!(connection instanceof RTCPeerConnection) || call === null) {
      return 0;
    }
    const context = new AudioContext();
    const analysers = connection
      .getTransceivers()
      .filter((t) => t.receiver.track.kind === "audio" && t.currentDirection !== "sendonly")
      .map((t) => {
        const analyser = context.createAnalyser();
        context.createMediaStreamSource(new MediaStream([t.receiver.track])).connect(analyser);
        return analyser;
      });
    const samples = new Float32Array(2048);
    let peak = 0;
    for (let i = 0; i < 20; i += 1) {
      await new Promise((resolve) => setTimeout(resolve, 50));
      for (const analyser of analysers) {
        analyser.getFloatTimeDomainData(samples);
        for (const sample of samples) {
          peak = Math.max(peak, Math.abs(sample));
        }
      }
    }
    await context.close();
    return peak;
  },
  /**
   * A frame of `user`'s camera as the browser plays it, drawn to a canvas and read back, or
   * `null` while the call shows no camera of theirs or no frame has arrived within two seconds.
   */
  cameraSample(user) {
    return sample(call?.state.cameras.find((shown) => shown.user === user));
  },
  /** As `cameraSample`, of `user`'s shared screen. */
  screenSample(user) {
    return sample(call?.state.screens.find((shown) => shown.user === user));
  },
  /**
   * Measures each of `streams` as `measure` does, at once, on the call's connection. A stream
   * with no sound, or no picture, is reported with no sections and no offsets.
   */
  async sync(names, delayMs, seconds) {
    const empty = (stream: string, audioMid: string | null, videoMid: string | null) => ({
      stream,
      audioMid,
      videoMid,
      offsets: [],
      sides: NO_SIDES,
      delays: NO_DELAYS,
    });
    if (!(connection instanceof RTCPeerConnection)) {
      return names.map((stream) => empty(stream, null, null));
    }
    const pc = connection;
    const of = (stream: string, kind: string) =>
      remoteSections().find(
        (s) => s.kind === kind && s.stream === stream && s.direction !== "inactive",
      )?.mid ?? null;
    const found = names.map((stream) => {
      const audioMid = of(stream, "audio");
      const videoMid = of(stream, "video");
      const video = pc.getTransceivers().find((t) => t.mid === videoMid)?.receiver;
      return { stream, audioMid, videoMid, video };
    });
    const pairs = found.flatMap(({ stream, audioMid, videoMid, video }) =>
      audioMid === null || videoMid === null || video === undefined
        ? []
        : [{ stream, audioMid, videoMid, video }],
    );
    const measured = await measure(pc, pairs, delayMs, seconds);
    return found.map(
      ({ stream, audioMid, videoMid }) =>
        measured.find((m) => m.stream === stream) ?? empty(stream, audioMid, videoMid),
    );
  },
  async referenceOffer() {
    const own = browserVoiceMedia();
    const pc = (await own.createConnection()) as RTCPeerConnection;
    const microphone = await own.getMicrophone(DEFAULT_DEVICE, 1);
    const stream = new MediaStream([microphone]);
    reference = { pc, tracks: [microphone], stream, media: own };
    pc.addTrack(microphone, stream);
    await pc.setLocalDescription(await pc.createOffer());
    return gathered(pc);
  },
  async referenceAddCamera() {
    if (reference?.stream == null) {
      throw new Error("no reference offered");
    }
    const camera = await reference.media.getCamera(DEFAULT_DEVICE);
    reference.tracks.push(camera);
    reference.stream.addTrack(camera);
    reference.pc.addTrack(camera, reference.stream);
    await reference.pc.setLocalDescription(await reference.pc.createOffer());
    return gathered(reference.pc);
  },
  async referenceRestartCamera() {
    const sending = reference?.pc
      .getTransceivers()
      .find((t) => t.currentDirection !== "stopped" && t.sender.track?.kind === "video");
    const old = sending?.sender.track;
    if (reference?.stream == null || sending === undefined || old == null) {
      throw new Error("the reference has no camera");
    }
    sending.stop();
    reference.stream.removeTrack(old);
    old.stop();
    const camera = await reference.media.getCamera(DEFAULT_DEVICE);
    reference.tracks = reference.tracks.filter((t) => t !== old).concat(camera);
    reference.stream.addTrack(camera);
    reference.pc.addTrack(camera, reference.stream);
    await reference.pc.setLocalDescription(await reference.pc.createOffer());
    return gathered(reference.pc);
  },
  async referenceAnswer(offer) {
    if (reference === null) {
      const own = browserVoiceMedia();
      const pc = (await own.createConnection()) as RTCPeerConnection;
      pc.ontrack = (event) => {
        if (event.track.kind === "audio") {
          own.play("reference", event.track);
        }
      };
      reference = { pc, tracks: [], stream: null, media: own };
    }
    await reference.pc.setRemoteDescription(offer);
    await reference.pc.setLocalDescription(await reference.pc.createAnswer());
    return gathered(reference.pc);
  },
  async referenceAccept(answer) {
    if (reference === null) {
      throw new Error("no reference offered");
    }
    await reference.pc.setRemoteDescription(answer);
  },
  async referenceMeasure(delayMs, seconds) {
    if (reference === null) {
      throw new Error("no reference answered");
    }
    const { pc } = reference;
    const transceiver = (kind: string) =>
      pc.getTransceivers().find((t) => t.receiver.track.kind === kind);
    const audio = transceiver("audio");
    const video = transceiver("video");
    if (audio?.mid == null || video?.mid == null) {
      throw new Error("the reference has no sound or no picture");
    }
    const [measured] = await measure(
      pc,
      [{ stream: "reference", audioMid: audio.mid, videoMid: video.mid, video: video.receiver }],
      delayMs,
      seconds,
    );
    if (measured === undefined) {
      throw new Error("the reference was not measured");
    }
    return measured;
  },
  referenceStop() {
    if (reference === null) {
      return;
    }
    reference.media.stop("reference");
    for (const track of reference.tracks) {
      track.stop();
    }
    reference.pc.close();
    reference = null;
  },
  async offerFile(name, size, allowDirect) {
    if (call === null) {
      throw new Error("no call");
    }
    const bytes = pattern(size);
    const offer = call.offerFile(new Blob([bytes]), name, allowDirect, 60);
    return { offer, sha256: await sha256(bytes) };
  },
  files() {
    const files = call?.state.files;
    return {
      offers: (files?.offers ?? []).map((o) => ({
        id: o.id,
        from: o.from,
        name: o.name,
        size: o.size,
        allowDirect: o.allowDirect,
        own: o.own,
      })),
      transfers: (files?.transfers ?? []).map((t) => ({
        offer: t.offer,
        peer: t.peer,
        role: t.role,
        mode: t.mode,
        name: t.name,
        size: t.size,
        bytes: t.bytes,
        status: t.status,
        route: t.route,
        endedBy: t.endedBy,
      })),
      relayMbps: files?.relayMbps ?? null,
    };
  },
  acceptOffer(offer, mode) {
    call?.acceptOffer(offer, mode);
  },
  async receivedHash(offer, peer) {
    const transfer = call?.state.files.transfers.find(
      (t) => t.offer === offer && t.peer === peer && t.role === "receiver",
    );
    if (transfer?.file == null) {
      return null;
    }
    return sha256(await transfer.file.arrayBuffer());
  },
  async report() {
    const state = call?.state;
    return {
      status: state?.status ?? "idle",
      error: state?.error ?? null,
      connection: connection?.connectionState ?? null,
      cameras: state?.cameras.map((camera) => camera.user) ?? [],
      screens: state?.screens.map((screen) => screen.user) ?? [],
      sharing: state?.sharingScreen ?? false,
      onHold: state?.onHold ?? [],
      sections: remoteSections(),
      signalling: sockets.at(-1)?.extensions ?? null,
      answered: sectionsOf(
        connection instanceof RTCPeerConnection ? connection.currentLocalDescription : null,
      ),
      streams: await streams(),
    };
  },
  leave() {
    call?.leave();
  },
};
