// A voice channel's call between two people in two browsers: each hears the other, through what
// either mutes and however loud each is for the other; the microphone and speaker move to the
// devices chosen; a signalling connection lost is taken up again; a moderator mutes and removes;
// and no microphone is open outside a call, for someone who may not speak, or in a browser that
// refuses it, which the call says.

import assert from "node:assert/strict";
import { audited } from "../audit.mjs";
import {
  api_of,
  hears,
  hears_nobody,
  noting,
  open_microphones,
  played,
  with_devices,
  without_speaker_choice,
} from "../calls.mjs";

/** Opens the menu of the call bar named `name`, and answers the devices it offers whose names
 *  match `devices`, which the browser lists a moment after the menu opens. */
async function offered(app, name, devices) {
  await app.click(name, "Button");
  await app.find("System default", "MenuItem");
  await app.find(devices, "MenuItem");
  return (await app.tree()).nodes
    .filter((node) => node.role === "MenuItem" && devices.test(node.name ?? ""))
    .map((node) => node.name);
}

/** Does `act`, which `app` marks with a sound. */
async function sounding(app, what, act) {
  const played = () => app.page.evaluate(() => window.noted.sounds.length);
  const before = await played();
  await act();
  await app.until(async () => (await played()) > before, `the sound of ${what}`);
}

/** Presses `item` in the menu of actions for `name` at their tile. */
async function act_on(app, name, item) {
  await app.click(`Actions for ${name}`, "Button");
  await app.click(item, "MenuItem");
}

/** As a browser whose user, or whose devices, let no microphone open. */
const failing_with = (name) => `
  MediaDevices.prototype.getUserMedia = async () => {
    throw new DOMException("", ${JSON.stringify(name)});
  };
`;

const closed = (app) =>
  app.until(async () => (await open_microphones(app)).length === 0, "the microphone to close");

/** The sockets of `app`'s calls, the latest last; one can be cut off as a network would. */
async function signalling_of(app) {
  const sockets = [];
  await app.page.routeWebSocket(/\/ws$/, (socket) => {
    socket.connectToServer();
    sockets.push(socket);
  });
  return sockets;
}

export default async function calling({ signed_in, open, launch_own, directory, name, other }) {
  const browser = await launch_own(with_devices(directory));
  const owner = await signed_in(null, { init: noting }, browser);
  const signalling = await signalling_of(owner);
  const api = api_of(owner);
  await owner.goto("/");
  await owner.find("lobby", "Link");
  const guest = await open({ init: noting }, browser);
  await guest.sign_in(other);
  await guest.find("lobby", "Link");

  // Reading a community asks for no microphone, and joining its call does.
  assert.deepEqual(await open_microphones(owner), []);
  for (const app of [owner, guest]) {
    await sounding(app, "joining", async () => {
      await app.click("lobby", "Link");
      await app.find("Voice connected", "Status");
    });
    assert.equal((await open_microphones(app)).length, 1);
  }
  await hears(owner);
  await hears(guest);
  await owner.find(`${other} is speaking`);
  assert.deepEqual(await audited(owner, "both"), []);

  // Muted, the guest is silent to the owner and marked so; unmuted, heard again.
  await guest.click("Mute", "Button");
  await owner.find("Muted");
  await hears_nobody(owner);
  assert.deepEqual(await audited(owner, "guest-muted"), []);
  await guest.click("Unmute", "Button");
  await hears(owner);

  // Muted for the owner alone, the guest still sends and is not played.
  await act_on(owner, other, "Mute for me");
  await owner.until(async () => (await played(owner, 1_500)) === 0, "the guest to be silent");
  await act_on(owner, other, "Unmute for me");
  await hears(owner);

  // Another microphone, whose sound goes on being sent and whose predecessor closes.
  const [before] = await open_microphones(owner);
  const microphones = await offered(owner, "Microphone settings", /^Fake Audio Input/);
  assert.deepEqual(await audited(owner, "microphones"), []);
  const next = microphones.find((name) => name !== before);
  assert.ok(next, `no microphone but ${before} among ${microphones.join(", ")}`);
  await owner.click(next, "MenuItem");
  await owner.until(async () => {
    const now = await open_microphones(owner);
    return now.length === 1 && now[0] === next;
  }, `${next} alone to be open`);
  await hears(guest);

  // Another speaker, which what is heard moves to.
  const [speaker] = await offered(owner, "Speaker settings", /^Fake Audio Output/);
  await owner.click(speaker, "MenuItem");
  await owner.until(
    () =>
      owner.page.evaluate(async (name) => {
        const devices = await navigator.mediaDevices.enumerateDevices();
        const chosen = devices.find(
          (device) => device.kind === "audiooutput" && device.label === name,
        );
        const playing = [...document.querySelectorAll("audio[data-voice-track]")];
        return playing.length > 0 && playing.every((audio) => audio.sinkId === chosen.deviceId);
      }, speaker),
    `the call to play through ${speaker}`,
  );
  await hears(owner);

  // The signalling connection lost, the call goes on and is taken up on another.
  assert.equal(signalling.length, 1);
  await signalling[0].close({ code: 4000 });
  await owner.until(async () => signalling.length === 2, "another signalling connection");
  await owner.find("Voice connected", "Status");
  await hears(owner);
  await hears(guest);

  // A moderator's mute, which the guest cannot lift.
  await act_on(owner, other, "Server mute");
  await guest.find(/^A moderator muted you/);
  await hears_nobody(owner);
  assert.deepEqual(await audited(guest, "server-muted"), []);
  await act_on(owner, other, "Server unmute");
  await guest.find("Mute", "Button");
  await hears(owner);

  // Someone who may no longer speak listens on, their microphone closed, and opens it again once
  // they may.
  const call = owner.page.url().split("/").at(-1);
  const { community } = await api("GET", `/channels/${call}`);
  const { data: roles } = await api("GET", `/communities/${community}/roles`);
  const everyone = roles.find((role) => role.everyone);
  const speaking = `/channels/${call}/overrides/${everyone.id}`;
  await api("PUT", speaking, { allow: [], deny: ["speak"] });
  await guest.find("You can listen here but not speak");
  await closed(guest);
  assert.deepEqual(await audited(guest, "listening-only"), []);
  await api("DELETE", speaking);
  await guest.find("Mute", "Button");
  await hears(owner);

  // Removed, told why, and no longer captured.
  await act_on(owner, other, "Remove from call");
  await guest.find("You were removed from the call");
  assert.deepEqual(await audited(guest, "removed"), []);
  await closed(guest);

  await sounding(owner, "leaving", async () => {
    await owner.click("Leave call", "Button");
    await owner.gone("Leave call", "Button");
  });
  await closed(owner);
  assert.equal(
    await owner.page.evaluate(() => document.querySelectorAll("audio[data-voice-track]").length),
    0,
  );

  // Someone joining to listen is never asked for a microphone.
  await api("PUT", speaking, { allow: [], deny: ["speak"] });
  await guest.page.reload();
  await guest.click("lobby", "Link");
  await guest.find("You can listen here but not speak");
  assert.equal(await guest.page.evaluate(() => window.noted.captures.length), 0);
  await api("DELETE", speaking);

  // The browser's own words for a moderator's question of a mute that does not stand, and for the
  // socket cut off.
  const expected = /\/voice-mutes\/|voice-server\/ws' failed/;
  assert.deepEqual(
    owner.errors.filter((error) => !expected.test(error)),
    [],
  );
  assert.deepEqual(guest.errors, []);

  // A microphone that does not open fails the join, and says what can be done of it.
  for (const [failure, words] of [
    ["NotAllowedError", /Microphone access was refused/],
    ["NotFoundError", /No microphone is connected/],
    ["NotReadableError", /Your microphone couldn't be sent/],
  ]) {
    const app = await signed_in("/", { init: failing_with(failure) }, browser);
    await app.click("lobby", "Link");
    await app.find("Microphone unavailable", "Status");
    await app.find(words);
    await app.shot(failure);
    assert.deepEqual(app.errors, []);
    await app.close();
  }

  // A browser that has allowed nothing names no device, so the call bar's menu says why and asks;
  // and one that lets a page choose no speaker says that.
  const locked = await signed_in("/", { init: without_speaker_choice });
  await locked.click("lobby", "Link");
  await locked.find("Microphone unavailable", "Status");
  await locked.click("Microphone settings", "Button");
  await locked.find(/^Your microphones and speakers are listed once Aspen may use the microphone/);
  assert.deepEqual(await audited(locked, "locked"), []);
  await locked.click("Allow microphone", "MenuItem");
  await locked.gone("Allow microphone", "MenuItem");
  await locked.click("Speaker settings", "Button");
  await locked.find(/^This browser cannot choose a speaker/);
  assert.deepEqual(locked.errors, []);
}
