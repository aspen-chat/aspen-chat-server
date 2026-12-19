// Lip sync: someone's camera is drawn in step with their voice, and a shared screen with its sound.
// The browser holds the two to each other as they arrive, so what is checked is that it does, and
// that the app keeps them so. One page sends a picture that flashes as its sound beeps. The other
// notes when the app copies each flash to be drawn and plays each beep, and when the browser's own
// `<video>` shows the flash and the track as received has the beep: how much later the app has each
// is what it adds, with the page idle and kept busy.

import assert from "node:assert/strict";
import { noting, with_devices } from "../calls.mjs";

/** How much further apart the app may draw a picture and play its sound than the browser gives it
 *  them, in milliseconds, in the middle of the readings: a sound 125 ms late is where people begin
 *  to notice (ITU-R BT.1359). */
const ADDED_MS = 125;

/** How far apart the browser may estimate it plays the two, as the calls of
 *  `scripts/check_calls.py` have it. It estimates only a sound and a picture it holds together. */
const ESTIMATED_MS = 1_000;

/** How many flashes are judged, the last of those seen. */
const FLASHES = 12;

/** Makes everything the page captures flash and beep together, for a tenth of every second. */
const flashing = () => {
  const made = () => {
    const context = new AudioContext();
    const gain = new GainNode(context, { gain: 0 });
    const beep = new OscillatorNode(context, { frequency: 440 });
    const sound = context.createMediaStreamDestination();
    beep.connect(gain).connect(sound);
    beep.start();
    const canvas = document.createElement("canvas");
    canvas.width = 640;
    canvas.height = 360;
    const drawing = canvas.getContext("2d");
    let beeping = Math.ceil(context.currentTime) + 1;
    const draw = () => {
      // The beeps are asked for ahead of time, so they start to the sample.
      while (beeping < context.currentTime + 2) {
        gain.gain.setValueAtTime(0.5, beeping);
        gain.gain.setValueAtTime(0, beeping + 0.1);
        beeping += 1;
      }
      drawing.fillStyle = context.currentTime % 1 < 0.1 ? "white" : "black";
      drawing.fillRect(0, 0, canvas.width, canvas.height);
      requestAnimationFrame(draw);
    };
    draw();
    return { picture: canvas.captureStream(60).getVideoTracks()[0], sound: sound.stream };
  };
  let camera;
  MediaDevices.prototype.getUserMedia = async (wanted) => {
    camera ??= made();
    return wanted.video ? new MediaStream([camera.picture]) : camera.sound.clone();
  };
  MediaDevices.prototype.getDisplayMedia = async () => {
    const { picture, sound } = made();
    return new MediaStream([picture, ...sound.getAudioTracks()]);
  };
};

/** Notes when each flash is copied into the app's own texture, the last it does of it before the
 *  frame it is in is presented. */
const noting_flashes = () => {
  window.flashes = [];
  const small = new OffscreenCanvas(1, 1).getContext("2d", { willReadFrequently: true });
  let bright = false;
  const { texImage2D } = WebGL2RenderingContext.prototype;
  WebGL2RenderingContext.prototype.texImage2D = function (...args) {
    const video = args.at(-1);
    if (video instanceof HTMLVideoElement) {
      small.drawImage(video, 0, 0, 1, 1);
      const was = bright;
      bright = small.getImageData(0, 0, 1, 1).data[0] > 128;
      if (bright && !was) {
        window.flashes.push(performance.now());
      }
    }
    return texImage2D.apply(this, args);
  };
};

/** Notes when each beep starts, off the page's thread, as the app plays it and as it is received, and
 *  when a `<video>` of the page's own shows each flash. */
const note_both = async () => {
  const processor = `
    registerProcessor("onsets", class extends AudioWorkletProcessor {
      quiet = 0;
      process([[samples]]) {
        const loud = samples?.findIndex((sample) => Math.abs(sample) > 0.02) ?? -1;
        if (loud >= 0 && this.quiet > 0.3) {
          this.port.postMessage(currentTime + loud / sampleRate);
        }
        this.quiet = loud >= 0 ? 0 : this.quiet + 128 / sampleRate;
        return true;
      }
    });`;
  await window.metering?.close();
  const context = (window.metering = new AudioContext({ latencyHint: "interactive" }));
  await context.audioWorklet.addModule(
    URL.createObjectURL(new Blob([processor], { type: "text/javascript" })),
  );
  const listen = (stream) => {
    const beeps = [];
    const onsets = new AudioWorkletNode(context, "onsets");
    context.createMediaStreamSource(stream).connect(onsets);
    onsets.connect(new GainNode(context, { gain: 0 })).connect(context.destination);
    onsets.port.onmessage = ({ data }) => {
      const { contextTime, performanceTime } = context.getOutputTimestamp();
      beeps.push(performanceTime + (data - contextTime) * 1_000);
    };
    return beeps;
  };
  const watch = (stream) => {
    const flashes = [];
    const video = Object.assign(document.createElement("video"), { muted: true });
    video.srcObject = stream;
    void video.play();
    const small = new OffscreenCanvas(1, 1).getContext("2d", { willReadFrequently: true });
    let bright = false;
    const look = (_, { presentationTime }) => {
      small.drawImage(video, 0, 0, 1, 1);
      const was = bright;
      bright = small.getImageData(0, 0, 1, 1).data[0] > 128;
      if (bright && !was) {
        flashes.push(presentationTime);
      }
      video.requestVideoFrameCallback(look);
    };
    video.requestVideoFrameCallback(look);
    return flashes;
  };
  const tracks = (kind) =>
    window.noted.connections
      .flatMap((connection) => connection.getReceivers())
      .map(({ track }) => track)
      .filter((track) => track.kind === kind && track.readyState === "live")
      .map((track) => new MediaStream([track]));
  const players = [...document.querySelectorAll("audio[data-voice-track]")];
  window.flashes.length = 0;
  window.both = {
    played: players.map((audio) => listen(audio.srcObject)),
    received: tracks("audio").map(listen),
    shown: tracks("video").map(watch),
  };
};

/** The middle of `readings`. */
const median = (readings) => readings.toSorted((a, b) => a - b)[Math.floor(readings.length / 2)];

/** How much later than the browser `app` draws each of the last flashes, and plays their beeps, and
 *  how long after its beep each flash is drawn. */
async function measured(app, what) {
  // What is sent starts a track at a time, and its sound may come after its picture.
  await app.page.waitForTimeout(3_000);
  await app.page.evaluate(note_both);
  await app.until(
    () =>
      app.page.evaluate((enough) => {
        const { played, received, shown } = window.both;
        const full = (lists) => lists.some((list) => list.length > enough);
        return window.flashes.length > enough && [played, received, shown].every(full);
      }, FLASHES + 2),
    `${what} to flash and beep`,
  );
  return app.page.evaluate((wanted) => {
    const fullest = (lists) => lists.toSorted((a, b) => b.length - a.length)[0];
    const { flashes } = window;
    const [played, received, shown] = ["played", "received", "shown"].map((name) =>
      fullest(window.both[name]),
    );
    /** How long after the nearest of `others` each of `times` comes. */
    const after = (times, others) =>
      times
        .map((time) =>
          others
            .map((other) => time - other)
            .reduce((near, apart) => (Math.abs(apart) < Math.abs(near) ? apart : near)),
        )
        .slice(-wanted);
    return {
      picture: after(flashes, shown),
      sound: after(played, received),
      apart: after(flashes, played),
    };
  }, FLASHES);
}

/** How long after its sound the browser estimates it plays each picture that has one. */
const estimated = (app) =>
  app.page.evaluate(async () => {
    const played = [];
    for (const connection of window.noted.connections) {
      const stats = [...(await connection.getStats()).values()].filter(
        (stat) => stat.type === "inbound-rtp" && stat.estimatedPlayoutTimestamp,
      );
      const of = (kind) => stats.filter((stat) => stat.kind === kind);
      for (const picture of of("video")) {
        for (const sound of of("audio")) {
          played.push(picture.estimatedPlayoutTimestamp - sound.estimatedPlayoutTimestamp);
        }
      }
    }
    return played;
  });

/** Holds `app`'s page for `ms` of every 100. */
const busy = (app, ms) =>
  app.page.evaluate((ms) => {
    clearInterval(window.busying);
    window.busying =
      ms > 0 &&
      setInterval(() => {
        const until = performance.now() + ms;
        while (performance.now() < until);
      }, 100);
  }, ms);

export default async function in_step({ signed_in, open, launch_own, directory, other }) {
  const browser = await launch_own(
    with_devices(directory, { args: ["--autoplay-policy=no-user-gesture-required"] }),
  );
  const owner = await signed_in("/", { init: [noting, noting_flashes], bypassCSP: true }, browser);
  const guest = await open({ init: [noting, flashing] }, browser);
  await guest.sign_in(other);
  for (const app of [owner, guest]) {
    await app.click("lobby", "Link");
    await app.find("Voice connected", "Status");
  }
  await owner.click("Mute", "Button");
  const figures = {};
  const measure = async (what) => {
    for (const held of [0, 60]) {
      await busy(owner, held);
      const readings = await measured(owner, what);
      const [picture, sound, apart] = [readings.picture, readings.sound, readings.apart]
        .map(median)
        .map(Math.round);
      const name = held ? `${what}, the page held ${held} ms of every 100` : what;
      figures[name] = { picture, sound, apart, estimated: await estimated(owner) };
    }
    await busy(owner, 0);
  };

  await guest.click("Turn on camera", "Button");
  await owner.find(`${other}'s camera`, "Image");
  await measure("a camera");
  await guest.click("Turn off camera", "Button");
  await owner.gone(`${other}'s camera`, "Image");
  await guest.click("Mute", "Button");
  await guest.click("Share screen", "Button");
  await owner.find(`${other}'s screen`, "Image");
  await measure("a screen");

  for (const [what, { picture, sound, apart, estimated }] of Object.entries(figures)) {
    console.log(`${what}: the app adds ${picture} ms, its sound ${sound}; drawn ${apart} ms after`);
    assert.ok(Math.abs(picture - sound) <= ADDED_MS, `${what}: ${picture} ms, ${sound} ms`);
    assert.ok(
      estimated.some((apart) => Math.abs(apart) <= ESTIMATED_MS),
      `${what}: ${estimated}`,
    );
  }
  assert.deepEqual([...owner.errors, ...guest.errors], []);
}
