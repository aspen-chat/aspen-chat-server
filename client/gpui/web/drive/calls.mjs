// What the scenarios of calls share: a browser with microphones and speakers of its own, and what
// its pages say of their calls: the sound each receives, what it plays of it, the microphones it
// has open, and the app's own sounds.

import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const RATE = 48_000;

/** Writes a sound like a voice's to `path`: two notes with their overtones, each 700 ms long with
 *  300 ms of silence after it. The server marks someone as speaking by their average over 300 ms
 *  (`voice_media::levels`), which Chromium's own beep is too short to raise. */
function write_voice(path) {
  const samples = Buffer.alloc(2 * 2 * RATE);
  for (const [second, pitch] of [180, 230].entries()) {
    for (let index = 0; index < 0.7 * RATE; index++) {
      const turn = (2 * Math.PI * pitch * index) / RATE;
      const sound = [1, 2, 3, 4].reduce((sum, over) => sum + Math.sin(over * turn) / over, 0);
      samples.writeInt16LE(Math.round(8_000 * sound), 2 * (second * RATE + index));
    }
  }
  const header = Buffer.alloc(44);
  header.write("RIFF", 0);
  header.writeUInt32LE(36 + samples.length, 4);
  header.write("WAVEfmt ", 8);
  header.writeUInt32LE(16, 16);
  header.writeUInt16LE(1, 20); // PCM
  header.writeUInt16LE(1, 22); // of one channel
  header.writeUInt32LE(RATE, 24);
  header.writeUInt32LE(2 * RATE, 28);
  header.writeUInt16LE(2, 32);
  header.writeUInt16LE(16, 34);
  header.write("data", 36);
  header.writeUInt32LE(samples.length, 40);
  writeFileSync(path, Buffer.concat([header, samples]));
}

/** What launches a browser whose devices are Chromium's fake ones, `cameras` of them cameras, its
 *  microphones sounding like a voice written in `directory`, and which every page may use. A screen
 *  asked for is a fake one too, shared without a picker; the browser is told of no display and no
 *  session bus, so it could reach no real one. `args` are further arguments of the browser's. */
export function with_devices(directory, { cameras = 1, args = [] } = {}) {
  const voice = join(directory, "voice.wav");
  write_voice(voice);
  const { PATH, HOME } = process.env;
  return {
    env: { PATH, HOME },
    args: [
      `--use-fake-device-for-media-stream=device-count=${cameras}`,
      `--use-file-for-fake-audio-capture=${voice}`,
      "--use-fake-ui-for-media-stream",
      ...args,
    ],
  };
}

/** Notes, before the page's own scripts run, what they make of calls. */
export const noting = () => {
  window.noted = { connections: [], captures: [], sounds: [] };
  const Connection = window.RTCPeerConnection;
  window.RTCPeerConnection = class extends Connection {
    constructor(...args) {
      super(...args);
      window.noted.connections.push(this);
    }
  };
  for (const asking of ["getUserMedia", "getDisplayMedia"]) {
    const capture = MediaDevices.prototype[asking];
    MediaDevices.prototype[asking] = async function (wanted) {
      const stream = await capture.call(this, wanted);
      window.noted.captures.push(...stream.getTracks());
      return stream;
    };
  }
  const { start } = AudioBufferSourceNode.prototype;
  AudioBufferSourceNode.prototype.start = function (...args) {
    this.noted = { looped: this.loop, seconds: this.buffer?.duration, playing: true };
    window.noted.sounds.push(this.noted);
    this.addEventListener("ended", () => (this.noted.playing = false));
    return start.apply(this, args);
  };
};

/** Makes the browser one that lets a page choose no speaker, as Safari. */
export const without_speaker_choice = () => {
  delete AudioContext.prototype.setSinkId;
  delete HTMLMediaElement.prototype.setSinkId;
};

/** The microphones the page has open, by their names. */
export const open_microphones = (app) =>
  app.page.evaluate(() =>
    window.noted.captures.filter((track) => track.readyState === "live").map(({ label }) => label),
  );

/** How many packets of others' voices the page has received since its calls began. Chromium counts
 *  the energy of what arrives past the volume it plays at, which is none here: the elements that
 *  pull it into Web Audio are muted (`webrtc/src/web/playback.rs`). */
const received = (app) =>
  app.page.evaluate(async () => {
    let packets = 0;
    for (const connection of window.noted.connections) {
      for (const stat of (await connection.getStats()).values()) {
        if (stat.type === "inbound-rtp" && stat.kind === "audio") {
          packets += stat.packetsReceived;
        }
      }
    }
    return packets;
  });

/** The loudest the page plays others within `ms`, past each person's volume, 0 for silence. */
export const played = (app, ms = 2_500) =>
  app.page.evaluate(async (ms) => {
    const context = new AudioContext();
    const analyser = context.createAnalyser();
    for (const audio of document.querySelectorAll("audio[data-voice-track]")) {
      if (!audio.paused && !audio.muted) {
        context.createMediaStreamSource(audio.srcObject).connect(analyser);
      }
    }
    const samples = new Float32Array(analyser.fftSize);
    let peak = 0;
    const until = performance.now() + ms;
    while (performance.now() < until) {
      analyser.getFloatTimeDomainData(samples);
      peak = Math.max(peak, ...samples.map(Math.abs));
      await new Promise((next) => setTimeout(next, 20));
    }
    await context.close();
    return peak;
  }, ms);

/** A peak at or above this is someone's voice; silence peaks at 0. */
const HEARD = 0.02;

/** Waits until `app` receives someone's voice and plays it. */
export async function hears(app) {
  const before = await received(app);
  await app.until(async () => (await received(app)) > before + 20, "someone's voice to arrive");
  await app.until(async () => (await played(app)) >= HEARD, "someone's voice to be played", 10_000);
}

/** Checks that `app` plays no voice, once what was on its way has been. */
export async function hears_nobody(app) {
  await app.page.waitForTimeout(1_000);
  const peak = await played(app);
  assert.ok(peak < HEARD, `someone who should be silent is played, peaking at ${peak}`);
}

/** Calls the deployment's API as the session `app` is signed in with. */
export function api_of(app) {
  let authorization;
  app.page.on("request", (request) => {
    authorization = request.headers().authorization ?? authorization;
  });
  return async (method, path, body) => {
    const answer = await app.page.request.fetch(`${app.origin}/api/v1${path}`, {
      method,
      headers: { authorization },
      ...(body === undefined ? {} : { data: body }),
    });
    assert.ok(answer.ok(), `${method} ${path} answered ${answer.status()}`);
    return answer.status() === 204 ? undefined : answer.json();
  };
}
