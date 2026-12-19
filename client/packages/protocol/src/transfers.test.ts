import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import type { ClientMessage, ServerMessage, TransferEnd } from "./generated/voiceSignal";
import {
  type FileSink,
  FileTransfers,
  routeOf,
  type TransferMode,
  type TransferRoute,
  type TransferState,
  type TransferStatus,
} from "./transfers";

/** A data channel whose other end is another fake's, delivering in order on the next tick. */
class FakeChannel {
  /** When set, nothing sent is delivered and the buffer only grows, as on a stalled link. */
  static stalled = false;
  peer: FakeChannel | null = null;
  readyState: RTCDataChannelState = "connecting";
  binaryType: BinaryType = "blob";
  bufferedAmount = 0;
  bufferedAmountLowThreshold = 0;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onbufferedamountlow: (() => void) | null = null;
  sent = 0;
  /** What was sent, message by message. */
  readonly messages: (ArrayBuffer | string)[] = [];

  open(): void {
    this.readyState = "open";
    this.onopen?.();
  }

  send(data: ArrayBuffer | string): void {
    const size = typeof data === "string" ? data.length : data.byteLength;
    this.sent += size;
    this.messages.push(data);
    if (FakeChannel.stalled) {
      this.bufferedAmount += size;
      return;
    }
    const peer = this.peer;
    queueMicrotask(() => {
      peer?.onmessage?.({ data } as MessageEvent);
    });
  }

  close(): void {
    if (this.readyState === "closed") {
      return;
    }
    this.readyState = "closed";
    const peer = this.peer;
    queueMicrotask(() => {
      if (peer !== null && peer.readyState !== "closed") {
        peer.readyState = "closed";
        peer.onclose?.();
      }
    });
  }
}

/** A peer connection that connects to its partner once both descriptions are set. */
class FakePeerConnection {
  static made: FakePeerConnection[] = [];
  /** When set, statistics are answered only once it resolves, as a slow `getStats` is. */
  static statsHeld: Promise<void> | null = null;
  readonly configuration: RTCConfiguration;
  localDescription: { type: string; toJSON(): RTCSessionDescriptionInit } | null = null;
  remoteDescription: RTCSessionDescriptionInit | null = null;
  connectionState = "new";
  sctp = { maxMessageSize: 262144 };
  onicecandidate: ((event: { candidate: null }) => void) | null = null;
  onconnectionstatechange: (() => void) | null = null;
  ondatachannel: ((event: { channel: FakeChannel }) => void) | null = null;
  channel: FakeChannel | null = null;
  channelLabel: string | null = null;
  partner: FakePeerConnection | null = null;
  closed = false;

  constructor(configuration: RTCConfiguration) {
    this.configuration = configuration;
    FakePeerConnection.made.push(this);
  }

  createDataChannel(label: string): FakeChannel {
    this.channelLabel = label;
    this.channel = new FakeChannel();
    return this.channel;
  }

  createOffer(): Promise<RTCSessionDescriptionInit> {
    return Promise.resolve({ type: "offer", sdp: "fake" });
  }

  createAnswer(): Promise<RTCSessionDescriptionInit> {
    return Promise.resolve({ type: "answer", sdp: "fake" });
  }

  setLocalDescription(description: RTCSessionDescriptionInit): Promise<void> {
    this.localDescription = { type: description.type, toJSON: () => description };
    return Promise.resolve();
  }

  setRemoteDescription(description: RTCSessionDescriptionInit): Promise<void> {
    this.remoteDescription = description;
    if (description.type === "answer") {
      // The offerer hears the answer: connect the two, the answerer's channel mirroring ours.
      const answerer = FakePeerConnection.made.find(
        (pc) => pc !== this && pc.remoteDescription?.type === "offer" && pc.partner === null,
      );
      if (answerer !== undefined && this.channel !== null) {
        this.partner = answerer;
        answerer.partner = this;
        const mirror = new FakeChannel();
        mirror.peer = this.channel;
        this.channel.peer = mirror;
        queueMicrotask(() => {
          for (const pc of [this, answerer]) {
            pc.connectionState = "connected";
            pc.onconnectionstatechange?.();
          }
          answerer.ondatachannel?.({ channel: mirror });
          mirror.open();
          this.channel?.open();
        });
      }
    }
    return Promise.resolve();
  }

  addIceCandidate(): Promise<void> {
    return Promise.resolve();
  }

  /**
   * The selected pair as Chromium reports it: relay candidates when only the relay was allowed.
   * A connection closed before the answer has none to give, as a browser's refuses.
   */
  async getStats(): Promise<Map<string, object>> {
    await FakePeerConnection.statsHeld;
    if (this.closed) {
      throw new DOMException("The connection is closed", "InvalidStateError");
    }
    const type = this.configuration.iceTransportPolicy === "relay" ? "relay" : "host";
    return Promise.resolve(
      new Map<string, object>([
        ["T", { type: "transport", selectedCandidatePairId: "P" }],
        ["P", { type: "candidate-pair", localCandidateId: "L", remoteCandidateId: "R" }],
        ["L", { type: "local-candidate", candidateType: type }],
        ["R", { type: "remote-candidate", candidateType: type }],
      ]),
    );
  }

  close(): void {
    this.closed = true;
    this.channel?.close();
  }
}

const SENDER = "00000000-0000-0000-0000-00000000000a";
const RECEIVER = "00000000-0000-0000-0000-00000000000b";
const OFFER = "00000000-0000-0000-0000-0000000000f1";

/**
 * Two devices in one call, and a voice server between them that routes the way the real one does.
 * `endedAfterMs` holds back each `transferEnded`, as a server slower than the peer connection's
 * own close.
 */
function call(relayMbps: number | null = 50, endedAfterMs = 0) {
  FakePeerConnection.made = [];
  FakePeerConnection.statsHeld = null;
  FakeChannel.stalled = false;
  const devices = new Map<string, FileTransfers>();
  const tell = (user: string, frame: ServerMessage): void => {
    devices.get(user)?.handle(frame);
  };
  const everyone = (frame: ServerMessage): void => {
    for (const user of devices.keys()) {
      tell(user, frame);
    }
  };
  const offers = new Map<
    string,
    { from: string; name: string; size: number; allowDirect: boolean }
  >();
  const serve = (user: string, frame: ClientMessage): void => {
    queueMicrotask(() => {
      switch (frame.type) {
        case "offerFile":
          offers.set(frame.offer, {
            from: user,
            name: frame.name,
            size: frame.size,
            allowDirect: frame.allowDirect,
          });
          everyone({
            type: "fileOffered",
            offer: {
              id: frame.offer,
              from: user,
              name: frame.name,
              size: frame.size,
              allowDirect: frame.allowDirect,
              expiresInMs: frame.validForSeconds * 1000,
            },
          });
          break;
        case "acceptFile": {
          const offer = offers.get(frame.offer);
          if (offer === undefined) {
            break;
          }
          const ice = [
            { urls: ["turn:voice.example:3478?transport=udp"], username: "u", credential: "c" },
          ];
          tell(offer.from, {
            type: "transferStarting",
            offer: frame.offer,
            peer: user,
            role: "sender",
            mode: frame.mode,
            name: offer.name,
            size: offer.size,
            iceServers: ice,
          });
          tell(user, {
            type: "transferStarting",
            offer: frame.offer,
            peer: offer.from,
            role: "receiver",
            mode: frame.mode,
            name: offer.name,
            size: offer.size,
            iceServers: ice,
          });
          everyone({
            type: "transferLinkChanged",
            link: { sender: offer.from, receiver: user },
            active: true,
          });
          break;
        }
        case "transferSignal":
          tell(frame.peer, {
            type: "transferSignal",
            offer: frame.offer,
            peer: user,
            signal: frame.signal,
          });
          break;
        case "endTransfer": {
          const ended: ServerMessage = {
            type: "transferEnded",
            offer: frame.offer,
            peer: user,
            reason: frame.reason,
          };
          setTimeout(() => {
            tell(frame.peer, ended);
          }, endedAfterMs);
          const sender = offers.get(frame.offer)?.from ?? user;
          everyone({
            type: "transferLinkChanged",
            link: { sender, receiver: sender === user ? frame.peer : user },
            active: false,
          });
          break;
        }
        default:
          break;
      }
    });
  };
  for (const user of [SENDER, RECEIVER]) {
    const device = new FileTransfers({
      send: (frame) => {
        serve(user, frame);
      },
      onChange: () => undefined,
      createPeerConnection: (configuration) =>
        new FakePeerConnection(configuration) as unknown as RTCPeerConnection,
      randomId: () => OFFER,
    });
    devices.set(user, device);
    device.reset({
      type: "ready",
      session: "00000000-0000-0000-0000-000000000005",
      user,
      audioSlots: 16,
      maxWatchedVideo: 25,
      resume: "secret",
      participants: [],
      offers: [],
      links: [],
      transfers: { relayMbps },
    });
  }
  const sender = devices.get(SENDER);
  const receiver = devices.get(RECEIVER);
  if (sender === undefined || receiver === undefined) {
    throw new Error("devices missing");
  }
  return { sender, receiver };
}

/** Lets queued deliveries and awaited promises run until nothing is left. */
async function settle(): Promise<void> {
  for (let i = 0; i < 200; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

function transferOf(state: { transfers: readonly TransferState[] }): TransferState | undefined {
  return state.transfers[0];
}

describe("FileTransfers", () => {
  it("sends an offered file to whoever accepts it", async () => {
    const { sender, receiver } = call();
    const bytes = new Uint8Array(200_000).map((_, i) => i % 251);
    sender.offer(new Blob([bytes]), "notes.bin", true, 60);
    await settle();
    expect(receiver.state.offers).toMatchObject([
      { id: OFFER, from: SENDER, name: "notes.bin", size: 200_000, allowDirect: true, own: false },
    ]);
    expect(sender.state.offers[0]?.own).toBe(true);
    expect(sender.state.failure).toBeNull();

    receiver.accept(OFFER, "directPreferred");
    await settle();

    const received = transferOf(receiver.state);
    expect(received).toMatchObject({ role: "receiver", status: "completed", bytes: 200_000 });
    expect(new Uint8Array(await (received?.file ?? new Blob()).arrayBuffer())).toEqual(bytes);
    expect(transferOf(sender.state)).toMatchObject({
      role: "sender",
      status: "completed",
      endedBy: "peer",
    });
    expect(sender.state.links).toEqual([]);
  });

  it("shows an offer taken again in place of its ended transfer", async () => {
    const { sender, receiver } = call();
    sender.offer(new Blob([new Uint8Array(200_000)]), "notes.bin", true, 60);
    await settle();
    receiver.accept(OFFER, "directPreferred");
    await settle();
    expect(transferOf(sender.state)).toMatchObject({ status: "completed" });
    FakeChannel.stalled = true;
    receiver.accept(OFFER, "directPreferred");
    await settle();
    for (const device of [sender, receiver]) {
      expect(device.state.transfers).toHaveLength(1);
      expect(transferOf(device.state)).toMatchObject({ status: "moving" });
    }
  });

  it("relays only when the receiver chose relayOnly", async () => {
    const { sender, receiver } = call();
    sender.offer(new Blob(["x"]), "a.txt", true, 60);
    await settle();
    receiver.accept(OFFER, "relayOnly");
    await settle();
    expect(FakePeerConnection.made.map((pc) => pc.configuration.iceTransportPolicy)).toEqual([
      "relay",
      "relay",
    ]);
    expect(transferOf(receiver.state)).toMatchObject({ mode: "relayOnly", route: "relayed" });
  });

  it("knows the route of a transfer that completes before its route was first read", async () => {
    const { sender, receiver } = call();
    let answerStats = (): void => undefined;
    FakePeerConnection.statsHeld = new Promise((resolve) => {
      answerStats = resolve;
    });
    const bytes = new Uint8Array(50_000).map((_, i) => i % 251);
    sender.offer(new Blob([bytes]), "quick.bin", true, 60);
    await settle();
    receiver.accept(OFFER, "directPreferred");
    await settle();
    // Every byte has moved while the first reading of the route is still on its way.
    expect(transferOf(receiver.state)?.bytes).toBe(50_000);
    expect(FakePeerConnection.made.every((pc) => !pc.closed)).toBe(true);

    answerStats();
    await settle();
    expect(transferOf(receiver.state)).toMatchObject({ status: "completed", route: "direct" });
    expect(transferOf(sender.state)).toMatchObject({ status: "completed", route: "direct" });
    expect(FakePeerConnection.made.every((pc) => pc.closed)).toBe(true);
  });

  it("closes both sides at once when either cancels", async () => {
    const { sender, receiver } = call();
    sender.offer(new Blob([new Uint8Array(50_000_000)]), "big.bin", true, 60);
    await settle();
    FakeChannel.stalled = true;
    receiver.accept(OFFER, "directPreferred");
    await settle();
    expect(transferOf(sender.state)).toMatchObject({ status: "moving" });
    receiver.cancel(OFFER, SENDER);
    expect(transferOf(receiver.state)).toMatchObject({ status: "cancelled", endedBy: "self" });
    await settle();
    expect(transferOf(sender.state)).toMatchObject({ status: "cancelled", endedBy: "peer" });
    expect(FakePeerConnection.made.every((pc) => pc.closed)).toBe(true);
  });

  it("hears a cancel whose connection closed ahead of the server's word as the cancel", async () => {
    const { sender, receiver } = call(50, 1_000);
    sender.offer(new Blob([new Uint8Array(50_000_000)]), "big.bin", true, 60);
    await settle();
    FakeChannel.stalled = true;
    receiver.accept(OFFER, "directPreferred");
    await settle();
    receiver.cancel(OFFER, SENDER);
    await settle();
    expect(transferOf(sender.state)).toMatchObject({ status: "moving" });
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    await settle();
    expect(transferOf(sender.state)).toMatchObject({ status: "cancelled", endedBy: "peer" });
  });

  it("fails a transfer whose channel closed once no verdict came within the grace", async () => {
    vi.useFakeTimers();
    // Runs what is due on the fake clock, a millisecond at a time, for `ms`.
    const pass = async (ms: number): Promise<void> => {
      for (let i = 0; i < ms; i++) {
        await vi.advanceTimersByTimeAsync(1);
      }
    };
    try {
      const { sender, receiver } = call();
      sender.offer(new Blob([new Uint8Array(50_000_000)]), "big.bin", true, 60);
      await pass(50);
      FakeChannel.stalled = true;
      receiver.accept(OFFER, "directPreferred");
      await pass(50);
      expect(transferOf(sender.state)).toMatchObject({ status: "moving" });
      // The receiver's connection drops: its channel closes and nobody tells the server.
      const offerer = FakePeerConnection.made.find((pc) => pc.channel !== null);
      offerer?.channel?.peer?.close();
      await pass(50);
      await vi.advanceTimersByTimeAsync(4_900);
      expect(transferOf(sender.state)).toMatchObject({ status: "moving" });
      await vi.advanceTimersByTimeAsync(100);
      expect(transferOf(sender.state)).toMatchObject({ status: "failed", endedBy: "self" });
    } finally {
      vi.useRealTimers();
    }
  });

  it("fails a transfer that brings more than was offered", async () => {
    const { sender, receiver } = call();
    // A file that states four bytes and holds ten.
    class Lying extends Blob {
      override get size(): number {
        return 4;
      }
    }
    sender.offer(new Lying(["0123456789"]), "ten.txt", true, 60);
    await settle();
    receiver.accept(OFFER, "directPreferred");
    await settle();
    expect(transferOf(receiver.state)).toMatchObject({ status: "failed" });
  });

  it("keeps a transfer going after its offer is withdrawn", async () => {
    const { sender, receiver } = call();
    sender.offer(new Blob([new Uint8Array(100_000)]), "keep.bin", true, 60);
    await settle();
    receiver.accept(OFFER, "directPreferred");
    // The server tells the sender a transfer is starting before any later withdrawal.
    while (transferOf(sender.state) === undefined) {
      await new Promise((resolve) => setTimeout(resolve, 0));
    }
    sender.handle({ type: "fileWithdrawn", offer: OFFER, reason: "expired" });
    receiver.handle({ type: "fileWithdrawn", offer: OFFER, reason: "expired" });
    await settle();
    expect(receiver.state.offers).toEqual([]);
    expect(transferOf(receiver.state)).toMatchObject({ status: "completed", bytes: 100_000 });
  });

  it("reads the route of the selected pair in either browser's shape", async () => {
    const pc = (entries: [string, object][]) =>
      ({ getStats: () => Promise.resolve(new Map(entries)) }) as unknown as RTCPeerConnection;
    // Chromium: the transport names the pair.
    expect(
      await routeOf(
        pc([
          ["T", { type: "transport", selectedCandidatePairId: "P" }],
          ["P", { type: "candidate-pair", localCandidateId: "L", remoteCandidateId: "R" }],
          ["L", { candidateType: "srflx" }],
          ["R", { candidateType: "relay" }],
        ]),
      ),
    ).toBe("relayed");
    // Firefox: the pair is marked nominated.
    expect(
      await routeOf(
        pc([
          [
            "Q",
            {
              type: "candidate-pair",
              nominated: false,
              state: "succeeded",
              localCandidateId: "X",
              remoteCandidateId: "Y",
            },
          ],
          [
            "P",
            {
              type: "candidate-pair",
              nominated: true,
              state: "succeeded",
              localCandidateId: "L",
              remoteCandidateId: "R",
            },
          ],
          ["L", { candidateType: "host" }],
          ["R", { candidateType: "srflx" }],
        ]),
      ),
    ).toBe("direct");
    expect(await routeOf(pc([]))).toBeNull();
  });

  it("writes to the file the receiver chose as it arrives, and keeps nothing in memory", async () => {
    const { sender, receiver } = call();
    const written: Uint8Array[] = [];
    const sink = { closed: false, aborted: false } as {
      closed: boolean;
      aborted: boolean;
    } & FileSink;
    sink.write = (chunk) => {
      written.push(new Uint8Array(chunk));
      return Promise.resolve();
    };
    sink.close = () => {
      sink.closed = true;
      return Promise.resolve();
    };
    sink.abort = () => {
      sink.aborted = true;
      return Promise.resolve();
    };
    const bytes = new Uint8Array(150_000).map((_, i) => i % 13);
    sender.offer(new Blob([bytes]), "to-disk.bin", true, 60);
    await settle();
    receiver.accept(OFFER, "directPreferred", sink);
    await settle();
    expect(transferOf(receiver.state)).toMatchObject({
      status: "completed",
      toDisk: true,
      file: null,
    });
    expect(sink.closed).toBe(true);
    expect(sink.aborted).toBe(false);
    const joined = new Uint8Array(written.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const chunk of written) {
      joined.set(chunk, at);
      at += chunk.length;
    }
    expect(joined).toEqual(bytes);
  });

  it("discards what was written of a file whose transfer is cancelled", async () => {
    const { sender, receiver } = call();
    const sink = {
      closed: false,
      aborted: false,
      write: () => Promise.resolve(),
      close() {
        this.closed = true;
        return Promise.resolve();
      },
      abort() {
        this.aborted = true;
        return Promise.resolve();
      },
    };
    sender.offer(new Blob([new Uint8Array(50_000_000)]), "big.bin", true, 60);
    await settle();
    FakeChannel.stalled = true;
    receiver.accept(OFFER, "directPreferred", sink);
    await settle();
    receiver.cancel(OFFER, SENDER);
    await settle();
    expect(sink.aborted).toBe(true);
    expect(sink.closed).toBe(false);
  });
});

/**
 * The shared vectors in `spec/file_transfer_vectors.json`, which the call engine's
 * `voice_client/tests/file_transfer_vectors.rs` runs too, so a phone or the GPUI desktop and a
 * browser decide each transfer between them alike.
 */
const vectors = JSON.parse(
  readFileSync(new URL("../../../../spec/file_transfer_vectors.json", import.meta.url), "utf8"),
) as {
  offerSeconds: { asked: number; sent: number }[];
  starting: { label: string; policies: { mode: TransferMode; policy: RTCIceTransportPolicy }[] };
  sending: { size: number; maxMessageSize?: number; chunks: number[] }[];
  pacing: { lowBytes: number; cases: { buffered: number; sends: boolean }[] };
  receiving: {
    name: string;
    offered: number;
    arriving: number[];
    status: TransferStatus;
    done: boolean;
    ended: TransferEnd | null;
  }[];
  progress: {
    intervalMs: number;
    offered: number;
    openAfterMs: number;
    arrivals: { afterMs: number; bytes: number; shows: number }[];
  };
  senderHears: { text: string; completes: boolean }[];
  verdict: {
    graceMs: number;
    cases: {
      name: string;
      role: "sender" | "receiver";
      ended: { afterMs: number; reason: TransferEnd } | null;
    }[];
  };
  routeReading: { intervalMs: number; stats: ({ id: string } & object)[]; route: TransferRoute };
  routes: { name: string; stats: ({ id: string } & object)[]; route: TransferRoute | null }[];
};

/** One device in a call, told frames by the test, with what it sent kept. */
function alone() {
  FakePeerConnection.made = [];
  FakePeerConnection.statsHeld = null;
  FakeChannel.stalled = false;
  const sent: ClientMessage[] = [];
  const device = new FileTransfers({
    send: (frame) => {
      sent.push(frame);
    },
    onChange: () => undefined,
    createPeerConnection: (configuration) =>
      new FakePeerConnection(configuration) as unknown as RTCPeerConnection,
    randomId: () => OFFER,
  });
  device.reset({
    type: "ready",
    session: "00000000-0000-0000-0000-000000000005",
    user: SENDER,
    audioSlots: 16,
    maxWatchedVideo: 25,
    resume: "secret",
    participants: [],
    offers: [],
    links: [],
    transfers: { relayMbps: 50 },
  });
  const starting = (
    role: "sender" | "receiver",
    size: number,
    mode: TransferMode = "directPreferred",
  ): FakePeerConnection => {
    device.handle({
      type: "transferStarting",
      offer: OFFER,
      peer: RECEIVER,
      role,
      mode,
      name: "file.bin",
      size,
      iceServers: [],
    });
    const pc = FakePeerConnection.made.at(-1);
    if (pc === undefined) {
      throw new Error("no peer connection");
    }
    return pc;
  };
  /** This device offering `bytes`, its transfer started and its channel made. */
  const sending = (
    bytes: number,
    mode: TransferMode = "directPreferred",
  ): { pc: FakePeerConnection; channel: FakeChannel } => {
    device.offer(new Blob([new Uint8Array(bytes)]), "file.bin", true, 60);
    const pc = starting("sender", bytes, mode);
    if (pc.channel === null) {
      throw new Error("the sender made no channel");
    }
    return { pc, channel: pc.channel };
  };
  /** This device receiving `size` bytes, the sender's channel arrived and open. */
  const receiving = (size: number): FakeChannel => {
    const pc = starting("receiver", size);
    const channel = new FakeChannel();
    pc.ondatachannel?.({ channel });
    channel.open();
    return channel;
  };
  return { device, sent, starting, sending, receiving };
}

/** What Chromium makes of an answer's `a=max-message-size` (RFC 8841, absent saying 64 KiB and 0
 * any size) as its `sctp.maxMessageSize`: the lesser of that and its own side's 256 KiB. */
function browserMaxMessageSize(answered: number | undefined): number {
  const own = 262144;
  if (answered === undefined) {
    return 65536;
  }
  return answered === 0 ? own : Math.min(answered, own);
}

function endedWith(sent: ClientMessage[]): TransferEnd | null {
  const frame = sent.find((frame) => frame.type === "endTransfer");
  return frame?.type === "endTransfer" ? frame.reason : null;
}

describe("file transfer vectors", () => {
  it.each(vectors.offerSeconds)("an offer asked for $asked s stands $sent s", ({ asked, sent }) => {
    const { device, sent: frames } = alone();
    device.offer(new Blob(["x"]), "a.txt", true, asked);
    expect(frames).toMatchObject([{ type: "offerFile", validForSeconds: sent }]);
  });

  it.each(vectors.starting.policies)("connects in $mode with $policy", ({ mode, policy }) => {
    const sender = alone().sending(1, mode).pc;
    expect(sender.configuration.iceTransportPolicy).toBe(policy);
    expect(sender.channelLabel).toBe(vectors.starting.label);
    const receiver = alone().starting("receiver", 1, mode);
    expect(receiver.configuration.iceTransportPolicy).toBe(policy);
  });

  it.each(vectors.sending)(
    "sends $size bytes as $chunks",
    async ({ size, maxMessageSize, chunks }) => {
      const { pc, channel } = alone().sending(size);
      pc.sctp = { maxMessageSize: browserMaxMessageSize(maxMessageSize) };
      channel.open();
      await settle();
      expect(
        channel.messages.map((message) =>
          typeof message === "string" ? message : message.byteLength,
        ),
      ).toEqual(chunks);
    },
  );

  it.each(vectors.pacing.cases)(
    "with $buffered bytes waiting, sends: $sends",
    async ({ buffered, sends }) => {
      const size = 3 * 65536;
      const { channel } = alone().sending(size);
      expect(channel.bufferedAmountLowThreshold).toBe(vectors.pacing.lowBytes);
      channel.bufferedAmount = buffered;
      channel.open();
      await settle();
      if (sends) {
        expect(channel.sent).toBe(size);
      } else {
        expect(channel.sent).toBe(0);
        channel.bufferedAmount = vectors.pacing.lowBytes;
        channel.onbufferedamountlow?.();
        await settle();
        expect(channel.sent).toBe(size);
      }
    },
  );

  it.each(vectors.receiving)("$name", async ({ offered, arriving, status, done, ended }) => {
    const { device, sent, receiving } = alone();
    const channel = receiving(offered);
    await settle();
    for (const size of arriving) {
      channel.onmessage?.({ data: new ArrayBuffer(size) } as MessageEvent);
      await settle();
    }
    expect(transferOf(device.state)?.status).toBe(status);
    expect(channel.messages.includes("done")).toBe(done);
    expect(endedWith(sent)).toBe(ended);
  });

  it.each(vectors.senderHears)("the sender hears $text", async ({ text, completes }) => {
    const { device, sending } = alone();
    const { channel } = sending(10);
    channel.open();
    await settle();
    channel.onmessage?.({ data: text } as MessageEvent);
    await settle();
    expect(transferOf(device.state)).toMatchObject(
      completes ? { status: "completed", endedBy: "peer" } : { status: "moving" },
    );
  });

  it.each(vectors.verdict.cases)("$name", async ({ role, ended }) => {
    vi.useFakeTimers();
    // Runs what is due on the fake clock, a millisecond at a time, for `ms`.
    const pass = async (ms: number): Promise<void> => {
      for (let i = 0; i < ms; i++) {
        await vi.advanceTimersByTimeAsync(1);
      }
    };
    try {
      const { device, sent, sending, receiving } = alone();
      let channel: FakeChannel;
      if (role === "sender") {
        channel = sending(10).channel;
        channel.open();
        await pass(10);
        expect(channel.sent).toBe(10);
      } else {
        channel = receiving(10);
        channel.onmessage?.({ data: new ArrayBuffer(4) } as MessageEvent);
        await pass(10);
      }
      expect(transferOf(device.state)?.status).toBe("moving");
      // The other side closes its end.
      channel.readyState = "closed";
      channel.onclose?.();
      if (ended === null) {
        await vi.advanceTimersByTimeAsync(vectors.verdict.graceMs - 1);
        expect(transferOf(device.state)?.status).toBe("moving");
        await vi.advanceTimersByTimeAsync(1);
        expect(transferOf(device.state)).toMatchObject({ status: "failed", endedBy: "self" });
        expect(endedWith(sent)).toBe("failed");
      } else {
        await vi.advanceTimersByTimeAsync(ended.afterMs);
        device.handle({
          type: "transferEnded",
          offer: OFFER,
          peer: RECEIVER,
          reason: ended.reason,
        });
        await vi.advanceTimersByTimeAsync(vectors.verdict.graceMs);
        expect(transferOf(device.state)).toMatchObject({ status: ended.reason, endedBy: "peer" });
        expect(endedWith(sent)).toBeNull();
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows progress as often as the vectors say", async () => {
    vi.useFakeTimers();
    try {
      const { offered, openAfterMs, arrivals } = vectors.progress;
      const { device, starting } = alone();
      const pc = starting("receiver", offered);
      await vi.advanceTimersByTimeAsync(openAfterMs);
      const channel = new FakeChannel();
      pc.ondatachannel?.({ channel });
      channel.open();
      for (const [index, { afterMs, bytes, shows }] of arrivals.entries()) {
        await vi.advanceTimersByTimeAsync(afterMs);
        channel.onmessage?.({ data: new ArrayBuffer(bytes) } as MessageEvent);
        await vi.advanceTimersByTimeAsync(0);
        expect(transferOf(device.state)?.bytes, `arrival ${String(index)}`).toBe(shows);
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("reads the route again as often as the vectors say", async () => {
    vi.useFakeTimers();
    try {
      const { intervalMs, stats, route } = vectors.routeReading;
      const { device, starting } = alone();
      const pc = starting("receiver", 10);
      let reported: ({ id: string } & object)[] = [];
      pc.getStats = () =>
        Promise.resolve(new Map<string, object>(reported.map((report) => [report.id, report])));
      pc.connectionState = "connected";
      pc.onconnectionstatechange?.();
      await vi.advanceTimersByTimeAsync(0);
      expect(transferOf(device.state)?.route).toBeNull();
      reported = stats;
      await vi.advanceTimersByTimeAsync(intervalMs - 1);
      expect(transferOf(device.state)?.route).toBeNull();
      await vi.advanceTimersByTimeAsync(1);
      expect(transferOf(device.state)?.route).toBe(route);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(vectors.routes)("$name", async ({ stats, route }) => {
    const pc = {
      getStats: () => Promise.resolve(new Map(stats.map((report) => [report.id, report]))),
    } as unknown as RTCPeerConnection;
    expect(await routeOf(pc)).toBe(route);
  });
});
