// A file whose upload ends just as its message is sent still goes with it, whichever of the app's
// tasks the key arrives between. Those tasks run on the page's timers, so the scenario holds the
// timers, lets in the deployment's word that the files arrived, and runs them a turn at a time,
// pressing Enter one turn later for each message it sends.
//
// A file the deployment refuses once Enter was pressed keeps its message in the box, unsent.

import assert from "node:assert/strict";

const FILES = ["first.txt", "second.txt"];

/** The turns the app takes to act on the word that a file arrived, and one more. */
const TURNS = 6;

/** Keeps the answer to each upload's confirmation until `let_go`, and every timer set from then
 *  until `thaw`, but for those each `turn` runs. */
const keeping = () => {
  window.kept = [];
  const fetched = window.fetch;
  window.fetch = async (request, ...rest) => {
    const answer = await fetched.call(window, request, ...rest);
    if (/\/attachments\/[^/]+\/confirm$/.test(answer.url)) {
      await new Promise((resolve) => window.kept.push(resolve));
    }
    return answer;
  };
  const timer = window.setTimeout;
  let frozen;
  window.setTimeout = (...given) => (frozen ? frozen.push(given) : timer.apply(window, given));
  window.let_go = () => {
    frozen = [];
    window.kept.splice(0).forEach((resolve) => resolve());
  };
  window.turn = () => frozen.splice(0).forEach((given) => timer.apply(window, given));
  window.thaw = () => {
    window.turn();
    frozen = undefined;
  };
};

async function attach(app) {
  const choosing = app.page.waitForEvent("filechooser");
  await app.click("Attach a file", "Button");
  await (
    await choosing
  ).setFiles(
    FILES.map((name) => ({ name, mimeType: "text/plain", buffer: Buffer.from(`${name}\n`) })),
  );
}

async function write(app, words) {
  await app.click("Message", "MultilineTextInput");
  await app.page.keyboard.type(words);
  await app.until(async () => (await written(app)) === words, "the words in the box");
}

const written = async (app) => (await app.find("Message", "MultilineTextInput")).aria.value;

const posts_message = (request) =>
  request.method() === "POST" && /\/channels\/[^/]+\/messages$/.test(request.url());

async function send_after(app, turns) {
  const words = `Both files, ${turns} turns on`;
  await attach(app);
  await app.until(
    () => app.page.evaluate((count) => window.kept.length === count, FILES.length),
    "the files to be confirmed",
  );
  await write(app, words);

  await app.page.evaluate(() => window.let_go());
  // Each wait is long enough for what the page reads between two turns.
  await app.page.waitForTimeout(100);
  for (let turn = 0; turn < turns; turn += 1) {
    await app.page.evaluate(() => window.turn());
    await app.page.waitForTimeout(100);
  }
  const posting = app.page.waitForRequest(posts_message);
  await app.page.keyboard.press("Enter");
  await app.page.evaluate(() => window.thaw());
  const posted = (await posting).postDataJSON();
  assert.equal(posted.content, words);
  assert.equal(
    posted.attachments.length,
    FILES.length,
    `a file was left out of the message sent ${turns} turns on`,
  );
  await app.until(async () => (await written(app)) !== words, "the box to empty");
}

async function refused(app) {
  const words = "Only with both files";
  const reservations = [];
  await app.page.route(
    (url) => url.pathname.endsWith("/api/v1/attachments"),
    (route) => reservations.push(route),
  );
  await attach(app);
  await write(app, words);
  await app.until(() => reservations.length === FILES.length, "the files to be reserved");
  let posted = false;
  app.page.on("request", (request) => {
    posted ||= posts_message(request);
  });
  await app.page.keyboard.press("Enter");
  await app.page.waitForTimeout(100);
  for (const route of reservations) {
    await route.fulfill({
      status: 400,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "Refused", status: 400, code: "validation" },
    });
  }
  // Long enough for a message to have been posted.
  await app.page.waitForTimeout(1000);
  await app.shot("refused");
  for (const file of FILES) {
    await app.find(`Remove ${file}`, "Button");
  }
  assert.equal(await written(app), words);
  assert.ok(!posted, "the message was sent without its files");
}

export default async function sending({ signed_in }) {
  const app = await signed_in("/", { init: keeping });
  await app.click("random", "ListBoxOption");
  await app.find("random", "Heading");
  for (let turns = 0; turns < TURNS; turns += 1) {
    await send_after(app, turns);
  }
  await app.shot("sent");
  assert.deepEqual(app.errors, []);
  await refused(app);
}
