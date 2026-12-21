// People to fill a call with, each an account of their own in a community of their own, so the one
// the scenarios share stays as they expect it. They have no app: one blank page holds a signalling
// socket and a peer connection for each, so the voice server has them in the call as it has anyone,
// sending nothing, and all a client shows of who is there and what they do is the deployment's.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { setTimeout } from "node:timers/promises";
import { fileURLToPath } from "node:url";

/** How far apart people join, past the once a second one address may open a socket to the voice
 *  server at for long (`voice_server/src/limits.toml`). */
const JOINS_APART_MS = 1_100;

/** In the page: joins the call `token` admits its holder to, as `name`, and answers once the peer
 *  connection is made. */
async function join_in_page({ name, url, token }) {
  const socket = new WebSocket(url);
  const connection = new RTCPeerConnection();
  const send = (message) => socket.send(JSON.stringify(message));
  window.calls ??= {};
  window.calls[name] = { send, socket, connection };
  // One offer is answered at a time, in order.
  let answered = Promise.resolve();
  const answer = async ({ connection: kind, revision, sdp }) => {
    await connection.setRemoteDescription({ type: "offer", sdp });
    await connection.setLocalDescription();
    send({ type: "answer", connection: kind, revision, sdp: connection.localDescription.sdp });
  };
  await new Promise((connected, failed) => {
    socket.addEventListener("open", () => send({ type: "identify", token }));
    socket.addEventListener("message", ({ data }) => {
      const message = JSON.parse(data);
      if (message.type === "offer") {
        answered = answered.then(() => answer(message)).catch(failed);
      } else if (message.type === "error" && message.fatal) {
        failed(new Error(`${name} was refused the call: ${message.detail}`));
      }
    });
    socket.addEventListener("close", () => failed(new Error(`${name}'s call closed`)));
    connection.addEventListener("connectionstatechange", () => {
      if (connection.connectionState === "connected") {
        connected();
      }
    });
  });
}

class Caller {
  #origin;
  #token;
  #page;

  constructor(origin, page, name, id, token) {
    Object.assign(this, { name, id });
    this.#origin = origin;
    this.#page = page;
    this.#token = token;
  }

  async #asks(method, path) {
    const answer = await fetch(`${this.#origin}/api/v1${path}`, {
      method,
      headers: { authorization: `Bearer ${this.#token}` },
    });
    assert.ok(answer.ok, `${method} ${path} answered ${answer.status}`);
    return answer.status === 204 ? undefined : answer.json();
  }

  /** Joins the call of the channel `channel`, or of the DM that rings them. */
  async join(channel) {
    const { candidates, token } = await this.#asks("POST", `/channels/${channel}/voice/join`);
    const url = `${candidates[0].url.replace(/^http/, "ws")}/ws`;
    await this.#page.evaluate(join_in_page, { name: this.name, url, token });
  }

  leave() {
    return this.#page.evaluate((name) => {
      const { send, socket, connection } = window.calls[name];
      send({ type: "leave" });
      socket.close();
      connection.close();
    }, this.name);
  }

  /** Declines the call of the DM `channel`, which rings them. */
  decline(channel) {
    return this.#asks("DELETE", `/channels/${channel}/voice/rings/@me`);
  }
}

/** Has each of `people` join the call of the channel `channel`, in order. */
export async function fill(people, channel) {
  for (const person of people) {
    await person.join(channel);
    await setTimeout(JOINS_APART_MS);
  }
}

/** Registers the owner of a new community and `count` people in it, by the example Cargo builds
 *  into CARGO_TARGET_DIR where it is set, and answers them all, the owner first. They call from a
 *  page of `browser`'s. */
export async function gather(browser, origin, count) {
  const run = spawnSync(
    "cargo",
    ["run", "--quiet", "-p", "aspen_gpui", "--example", "crowd", "--", origin, `${count}`],
    {
      cwd: fileURLToPath(new URL("../../", import.meta.url)),
      stdio: ["ignore", "pipe", "inherit"],
      encoding: "utf8",
    },
  );
  assert.equal(run.status, 0, `gathering a crowd failed (${run.status ?? run.error})`);
  const page = await browser.newPage();
  return run.stdout
    .trim()
    .split("\n")
    .map((line) => new Caller(origin, page, ...line.split(" ")));
}
