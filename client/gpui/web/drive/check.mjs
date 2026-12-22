// Checks the GPUI client's web build in headless Chromium against a deployment that serves it.
//
//   node client/gpui/web/drive/check.mjs <origin> <directory> [scenario…]
//
// `<origin>` is an Ultra Lite deployment of your own whose `--runtime` directory holds, as
// `web-client`, a build made with `build.py --automation`; it must allow registration without an
// invite. Where ASPEN_OPERATOR is its operator command (`aspen-ul --data <data> --runtime <runtime>`,
// split at spaces), `auditing` opens the Administration Dashboard too, and says it left it out where
// it is not. Screenshots are saved in `<directory>`, a folder for each scenario, emptied first. Look
// at every one: what the canvas draws is checked here only where the accessibility tree says it.
//
// Each scenario is a file in `scenarios/`, and all of them run unless some are named. Cargo builds
// the example that registers the accounts into CARGO_TARGET_DIR where it is set.

import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, rmSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { App, launch } from "./driver.mjs";

const [origin, directory, ...asked] = process.argv.slice(2);
if (!origin || !directory) {
  console.error("usage: check.mjs <origin> <directory> [scenario…]");
  process.exit(2);
}
const scenarios = new URL("scenarios/", import.meta.url);
const known = readdirSync(scenarios)
  .map((file) => basename(file, ".mjs"))
  .sort();
const unknown = asked.filter((name) => !known.includes(name));
if (unknown.length > 0) {
  console.error(`no scenario is named ${unknown.join(", ")}; there are ${known.join(", ")}`);
  process.exit(2);
}

/** Registers an account with a community and some history, and the account it shares them with,
 *  and answers their names. */
function register() {
  const run = spawnSync(
    "cargo",
    ["run", "--quiet", "-p", "aspen_gpui", "--example", "register", "--", origin],
    {
      cwd: fileURLToPath(new URL("../../", import.meta.url)),
      stdio: ["ignore", "pipe", "inherit"],
      encoding: "utf8",
    },
  );
  if (run.status !== 0) {
    throw new Error(`registering an account failed (${run.status ?? run.error})`);
  }
  return run.stdout.trim().split("\n");
}

const command = process.env.ASPEN_OPERATOR?.split(" ");
/** Runs an operator subcommand against the deployment, where its command was given. */
const operator =
  command &&
  ((...args) => {
    const run = spawnSync(command[0], [...command.slice(1), ...args], { stdio: "ignore" });
    if (run.status !== 0) {
      throw new Error(`${args.join(" ")} failed (${run.status ?? run.error})`);
    }
  });

const browser = await launch();
let failed = 0;
// A promise a scenario let go of that fails is a failure of the scenario running, or last run,
// reported with it, rather than the end of every scenario after it, which Node's default is.
let let_go = [];
process.on("unhandledRejection", (error) => {
  let_go.push(error);
});
/** Reports what `scenario` let go of that failed, the turn of the event loop that tells of a
 *  rejection having come first, counting the scenario as failed once whatever else it failed by:
 *  `before` is how many had failed before it. */
const unhandled = async (scenario, before) => {
  await new Promise((resolve) => setImmediate(resolve));
  if (let_go.length > 0) {
    failed = before + 1;
    for (const error of let_go) {
      console.log(`FAIL ${scenario}, a promise nothing waited for: ${error?.stack ?? error}`);
    }
  }
  let_go = [];
};
// The deployment limits how often one address signs in, so the scenarios share an account, and
// the sessions of `signed_in` a browser storage.
const [name, other] = register();
let storage;
for (const scenario of asked.length > 0 ? asked : known) {
  const { default: run } = await import(new URL(`${scenario}.mjs`, scenarios));
  const opened = [];
  const launched = [];
  const at = join(resolve(directory), scenario);
  // Only what an earlier run of this scenario saved.
  rmSync(at, { recursive: true, force: true });
  mkdirSync(at, { recursive: true });
  const open = async (context, within = browser) => {
    const app = await App.open(within, origin, at, context);
    opened.push(app);
    return app;
  };
  // A browser of the scenario's own, closed once the scenario is over and what it failed at saved.
  const launch_own = async (options) => {
    const own = await launch(options);
    launched.push(own);
    return own;
  };
  // A page at `path`, or not yet loaded where that is `null`, in a browser of the scenario's own
  // where it needs one.
  const signed_in = async (path = "/", context = {}, within = browser) => {
    if (!storage) {
      const first = await App.open(browser, origin, at);
      await first.sign_in(name);
      await first.find("Settings", "Button");
      storage = await first.context.storageState();
      await first.close();
    }
    const app = await open({ storageState: storage, ...context }, within);
    if (path !== null) {
      await app.goto(path);
    }
    return app;
  };
  const start = Date.now();
  const before = failed;
  try {
    await run({
      browser,
      origin,
      name,
      other,
      operator,
      open,
      signed_in,
      launch_own,
      directory: at,
    });
    console.log(`PASS ${scenario} (${((Date.now() - start) / 1000).toFixed(1)} s)`);
  } catch (error) {
    failed = before + 1;
    console.log(`FAIL ${scenario}: ${error.stack}`);
    for (const app of opened) {
      await app.shot("failed").catch(() => undefined);
    }
  }
  for (const app of opened) {
    await app.close().catch((error) => {
      failed = before + 1;
      console.log(`FAIL ${scenario}, closing: ${error.stack}`);
    });
  }
  for (const own of launched) {
    await own.close().catch((error) => {
      failed = before + 1;
      console.log(`FAIL ${scenario}, closing its browser: ${error.stack}`);
    });
  }
  await unhandled(scenario, before);
}
await browser.close();
console.log(failed === 0 ? "every scenario passed" : `${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
