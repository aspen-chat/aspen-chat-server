/**
 * Generates TypeScript from the server's machine-readable API descriptions.
 *
 * Inputs (repository root, all gitignored; the first two produced by
 * `cargo run -p aspen-chat-server -- --gen-openapi-schema`):
 *   - openapi.yaml        REST API
 *   - event_schema.json   JSON Schema (draft 2020-12) of the WebSocket protocol: `ClientMessage`,
 *                         `ServerMessage`, and the `ServerEvent` union they carry
 *   - voice_signal_schema.json  JSON Schema of the voice server's signalling frames, produced by
 *                         `cargo run -p voice_server -- --gen-signal-schema`
 *   - call_bridge_schema.json  JSON Schema of the mobile call engine's snapshot, which the apps'
 *                         web views read of it, produced by
 *                         `cargo run -p voice_client --bin call-bridge-schema`
 *
 * Outputs (src/generated/, gitignored):
 *   - openapi.ts          `paths` and `components` types consumed by openapi-fetch
 *   - limits.ts           `LIMITS`, the registry of request limits (`app::limits::LIMITS`), which
 *                         openapi.yaml carries under `x-limits`
 *   - events.ts           `ClientMessage`, `ServerMessage`, `ServerEvent`, and the record types
 *   - event_schema.json   verbatim copy, loaded by the runtime validator in ../src/events.ts
 *   - voiceSignal.ts      `ClientMessage` and `ServerMessage` of the voice signalling protocol
 *   - callTiming.ts       `CALL_TIMING`, the call engines' waits (`voice_protocol::timing`), which
 *                         voice_signal_schema.json carries under `x-callTiming`
 *   - callBridge.ts       `CallState` and its parts, as the mobile apps' `NativeCall` reads them
 *
 * Usage: `pnpm codegen [--regen | --check | --warn-stale]`. When an input is missing, or `--regen`
 * asks for them afresh, they are fetched from CI if it wrote them for this checkout's Rust code
 * (`schemasFromCi`), and otherwise its generators are asked to produce them, which needs a Rust
 * toolchain; consuming them needs neither. Whatever writes them records the checkout's fingerprint
 * beside them (`serverFingerprint.ts`). Otherwise the recorded fingerprint is compared with the
 * checkout's first, and on a difference codegen stops, saying to run `pnpm codegen:regen`, rather
 * than generate from schemas that may be stale or fetch new ones unasked. `--check` only compares,
 * for the scripts that read the generated code without generating it (`dev`, `test`);
 * `--warn-stale`, which `pnpm install` runs, says so and leaves the generated code as it is,
 * rather than fail the install.
 */

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { compile, type JSONSchema } from "json-schema-to-typescript";
import openapiTS, { astToString } from "openapi-typescript";
import { parse as parseYaml } from "yaml";
import {
  capture,
  checkoutFingerprint,
  OUTSIDE_THE_SERVERS,
  recordFingerprint,
  repoRoot,
  staleness,
} from "./serverFingerprint";

const here = dirname(fileURLToPath(import.meta.url));
const openapiPath = resolve(repoRoot, "openapi.yaml");
const eventSchemaPath = resolve(repoRoot, "event_schema.json");
const voiceSchemaPath = resolve(repoRoot, "voice_signal_schema.json");
const callBridgeSchemaPath = resolve(repoRoot, "call_bridge_schema.json");
const outDir = resolve(here, "../src/generated");

const banner = `/* eslint-disable */
/**
 * GENERATED FILE. Do not edit.
 * Produced by \`pnpm codegen\` (client/packages/protocol/scripts/codegen.ts) from the server's
 * schema output. Change the Rust types and regenerate instead.
 */
`;

/** The inputs, by their names at the repository root and in CI's `schemas` artifact. */
const SCHEMA_FILES = [
  "openapi.yaml",
  "event_schema.json",
  "voice_signal_schema.json",
  "call_bridge_schema.json",
] as const;

/** How far back through this checkout's history to look for a commit CI built. */
const ANCESTORS_SEARCHED = 500;
/** How many of CI's latest runs to look among. */
const RUNS_LISTED = 200;

/**
 * Whether the working tree's servers are `commit`'s: no tracked change since it outside
 * `OUTSIDE_THE_SERVERS`, and no new file there either. `git diff --quiet` answers 1 for a
 * difference; any other failure propagates.
 */
function serversAsAt(commit: string): boolean {
  const untracked = capture("git", [
    "ls-files",
    "--others",
    "--exclude-standard",
    "--",
    ".",
    ...OUTSIDE_THE_SERVERS,
  ]);
  if (untracked.trim() !== "") {
    return false;
  }
  try {
    execFileSync("git", ["diff", "--quiet", commit, "--", ".", ...OUTSIDE_THE_SERVERS], {
      cwd: repoRoot,
      stdio: "ignore",
    });
    return true;
  } catch (error) {
    if ((error as { status?: unknown }).status === 1) {
      return false;
    }
    throw error;
  }
}

interface CiRun {
  databaseId: number;
  headSha: string;
  status: string;
}

/**
 * Fetches the inputs from the `schemas` artifact CI's `servers` job uploads (`ci.yml`), through
 * the GitHub CLI, which must be signed in, since GitHub serves artifacts to signed-in users alone.
 * It takes the newest commit of this checkout's history that a finished CI run built, and only
 * when the servers have not changed since it (`serversAsAt`): the artifact describes that
 * commit's servers and no other. A run whose servers job failed, or whose artifact has expired,
 * has none, and the next run of the commit, or an older commit, is tried. Answers whether the
 * inputs are now in place; each way it can come up empty is said, and the caller generates them.
 */
function schemasFromCi(): boolean {
  let runs: CiRun[];
  try {
    runs = JSON.parse(
      capture("gh", [
        "run",
        "list",
        "--workflow",
        "ci.yml",
        "--limit",
        String(RUNS_LISTED),
        "--json",
        "databaseId,headSha,status",
      ]),
    ) as CiRun[];
  } catch (error) {
    console.log(
      "codegen: CI's runs could not be listed through the GitHub CLI (`gh`); install it and " +
        "sign in with `gh auth login` to fetch the schemas CI wrote.",
      error instanceof Error ? error.message.trim() : error,
    );
    return false;
  }
  const runsOf = new Map<string, number[]>();
  for (const run of runs) {
    if (run.status === "completed") {
      runsOf.set(run.headSha, [...(runsOf.get(run.headSha) ?? []), run.databaseId]);
    }
  }
  const history = capture("git", ["rev-list", `--max-count=${String(ANCESTORS_SEARCHED)}`, "HEAD"])
    .split("\n")
    .filter((commit) => commit !== "");
  for (const commit of history) {
    const ids = runsOf.get(commit);
    if (ids === undefined) {
      continue;
    }
    // Older commits differ from the servers here by at least as much.
    if (!serversAsAt(commit)) {
      console.log(
        `codegen: the servers have changed since ${commit.slice(0, 12)}, the newest commit CI ` +
          "built, so its schemas do not describe them.",
      );
      return false;
    }
    for (const id of ids) {
      const into = mkdtempSync(join(tmpdir(), "aspen-schemas-"));
      try {
        try {
          capture("gh", ["run", "download", String(id), "--name", "schemas", "--dir", into]);
        } catch {
          console.log(`codegen: CI run ${String(id)} has no schemas to fetch; trying another.`);
          continue;
        }
        if (SCHEMA_FILES.some((file) => !existsSync(join(into, file)))) {
          console.log(`codegen: CI run ${String(id)}'s schemas lack a file; trying another.`);
          continue;
        }
        for (const file of SCHEMA_FILES) {
          copyFileSync(join(into, file), resolve(repoRoot, file));
        }
        console.log(
          `codegen: fetched the schemas of ${commit.slice(0, 12)} from CI run ${String(id)}`,
        );
        return true;
      } finally {
        rmSync(into, { recursive: true, force: true });
      }
    }
  }
  console.log("codegen: no CI run of this checkout's history has schemas left to fetch.");
  return false;
}

function regenerateServerSchemas(): void {
  console.log("codegen: running the server's schema generator via cargo");
  execFileSync("cargo", ["run", "-p", "aspen-chat-server", "--", "--gen-openapi-schema"], {
    cwd: repoRoot,
    stdio: "inherit",
  });
  console.log("codegen: running the voice server's schema generator via cargo");
  execFileSync("cargo", ["run", "-p", "voice_server", "--", "--gen-signal-schema"], {
    cwd: repoRoot,
    stdio: "inherit",
  });
  console.log("codegen: running the call engine's schema generator via cargo");
  execFileSync("cargo", ["run", "-p", "voice_client", "--bin", "call-bridge-schema"], {
    cwd: repoRoot,
    stdio: "inherit",
  });
}

/**
 * The server emits draft 2020-12, where `$ref` may sit beside `properties` and every keyword
 * applies. json-schema-to-typescript predates that rule and would drop the siblings, so each
 * such object is rewritten as an equivalent `allOf` before compilation; so is a `$ref` beside
 * only a `description`, which it would otherwise inline under a name of its own rather than
 * naming the definition. A schema of prose alone admits any value, which it would read as an
 * object, so it is typed `unknown`. The runtime validator loads the untouched schema.
 */
function liftRefSiblings(node: unknown): unknown {
  if (Array.isArray(node)) {
    return node.map(liftRefSiblings);
  }
  if (node === null || typeof node !== "object") {
    return node;
  }
  const record = node as Record<string, unknown>;
  const rewritten: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(record)) {
    rewritten[key] = liftRefSiblings(value);
  }
  const keys = Object.keys(rewritten);
  const prose = (k: string) =>
    (k === "description" || k === "title") && typeof rewritten[k] === "string";
  if (keys.length > 0 && keys.every(prose)) {
    return { ...rewritten, tsType: "unknown" };
  }
  const besidesRef = keys.filter((k) => k !== "$ref");
  if (typeof rewritten.$ref === "string" && besidesRef.length > 0) {
    const { $ref, description, title, ...rest } = rewritten;
    const members = Object.keys(rest).length > 0 ? [{ $ref }, rest] : [{ $ref }];
    const lifted: Record<string, unknown> = { allOf: members };
    if (description !== undefined) lifted.description = description;
    if (title !== undefined) lifted.title = title;
    return lifted;
  }
  return rewritten;
}

async function generateOpenApi(): Promise<void> {
  const ast = await openapiTS(pathToFileURL(openapiPath), {
    exportType: true,
    arrayLength: false,
    rootTypes: false,
  });
  await writeFile(resolve(outDir, "openapi.ts"), banner + astToString(ast));
  await writeFile(
    resolve(outDir, "limits.ts"),
    limits(parseYaml(await readFile(openapiPath, "utf8")) as unknown),
  );
}

/** Where openapi.yaml carries the registry of request limits (`schema::limits::VALUES_KEY`). */
const LIMITS_KEY = "x-limits";

/**
 * `LIMITS` as a module: every limit the document names, each a whole number, typed as the
 * `Limits` that `GET /deployment` answers, so whatever stands in for a deployment answers as one.
 */
function limits(document: unknown): string {
  const values =
    typeof document === "object" && document !== null
      ? (document as Record<string, unknown>)[LIMITS_KEY]
      : undefined;
  if (typeof values !== "object" || values === null || Array.isArray(values)) {
    throw new Error(`openapi.yaml carries no ${LIMITS_KEY} object`);
  }
  const entries = Object.entries(values as Record<string, unknown>);
  for (const [name, value] of entries) {
    if (typeof value !== "number" || !Number.isInteger(value)) {
      throw new Error(`${LIMITS_KEY}.${name} is not a whole number`);
    }
  }
  return `${banner}
import type { components } from "./openapi";

/** The deployment's request limits, as \`app::limits::LIMITS\` writes them. */
export const LIMITS = ${JSON.stringify(Object.fromEntries(entries), null, 2)} as const satisfies components["schemas"]["Limits"];
`;
}

async function generateEvents(): Promise<void> {
  const raw = await readFile(eventSchemaPath, "utf8");
  const schema = JSON.parse(raw) as JSONSchema;
  const compilable = liftRefSiblings(schema) as JSONSchema;
  const source = await compile(compilable, "EventStreamProtocol", {
    bannerComment: banner,
    additionalProperties: false,
    strictIndexSignatures: true,
    unknownAny: true,
    cwd: dirname(eventSchemaPath),
    // The schema's own `$defs` are compiled in place; nothing is fetched.
    $refOptions: { resolve: { external: false } },
  });
  await writeFile(resolve(outDir, "events.ts"), source);
  await writeFile(resolve(outDir, "event_schema.json"), raw);
}

async function generateVoiceSignal(): Promise<void> {
  const raw = await readFile(voiceSchemaPath, "utf8");
  const schema = JSON.parse(raw) as JSONSchema;
  const compilable = liftRefSiblings(schema) as JSONSchema;
  const source = await compile(compilable, "VoiceSignalProtocol", {
    bannerComment: banner,
    additionalProperties: false,
    strictIndexSignatures: true,
    unknownAny: true,
    cwd: dirname(voiceSchemaPath),
    $refOptions: { resolve: { external: false } },
  });
  await writeFile(resolve(outDir, "voiceSignal.ts"), source);
  await writeFile(resolve(outDir, "callTiming.ts"), callTiming(schema));
}

/** Where voice_signal_schema.json carries the call engines' waits (`timing::SCHEMA_KEY`). */
const CALL_TIMING_KEY = "x-callTiming";

/**
 * `CALL_TIMING` as a module: every wait the schema names, each a finite number, written as the
 * value it is, so the web client's engine waits as the phones' does.
 */
function callTiming(schema: JSONSchema): string {
  const timing = (schema as Record<string, unknown>)[CALL_TIMING_KEY];
  if (typeof timing !== "object" || timing === null || Array.isArray(timing)) {
    throw new Error(`voice_signal_schema.json carries no ${CALL_TIMING_KEY} object`);
  }
  const entries = Object.entries(timing as Record<string, unknown>);
  for (const [name, value] of entries) {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new Error(`${CALL_TIMING_KEY}.${name} is not a number`);
    }
  }
  return `${banner}
/** The call engines' waits, as \`voice_protocol::timing::CALL_TIMING\` writes them. */
export const CALL_TIMING = ${JSON.stringify(Object.fromEntries(entries), null, 2)} as const;
`;
}

async function generateCallBridge(): Promise<void> {
  const raw = await readFile(callBridgeSchemaPath, "utf8");
  const schema = JSON.parse(raw) as JSONSchema;
  const compilable = liftRefSiblings(schema) as JSONSchema;
  const source = await compile(compilable, "CallState", {
    bannerComment: banner,
    additionalProperties: false,
    strictIndexSignatures: true,
    unknownAny: true,
    cwd: dirname(callBridgeSchemaPath),
    $refOptions: { resolve: { external: false } },
  });
  await writeFile(resolve(outDir, "callBridge.ts"), source);
}

async function main(): Promise<void> {
  const regen = process.argv.includes("--regen");
  const checkOnly = process.argv.includes("--check");
  const warnStale = process.argv.includes("--warn-stale");
  const inputs = [openapiPath, eventSchemaPath, voiceSchemaPath, callBridgeSchemaPath];
  const missing = inputs.filter((path) => !existsSync(path));
  if (!regen && (checkOnly || missing.length === 0)) {
    const stale = missing.length > 0 ? `${missing.join(", ")} missing.` : staleness();
    if (stale !== null) {
      const told = `codegen: ${stale} Run \`pnpm codegen:regen\` in client/ to write the schemas afresh and generate from them.`;
      if (warnStale) {
        console.warn(`${told} The generated code is left as it is until then.`);
      } else {
        console.error(told);
        process.exitCode = 1;
      }
      return;
    }
    if (checkOnly) {
      return;
    }
  } else {
    if (missing.length > 0) {
      console.log(`codegen: ${missing.join(", ")} missing`);
    }
    // Taken before the schemas are written, so an edit made meanwhile reads as stale afterwards.
    const fingerprint = checkoutFingerprint();
    if (!schemasFromCi()) {
      try {
        regenerateServerSchemas();
      } catch (error) {
        console.error(
          "codegen: could not run the server's schema generator. Install a Rust toolchain, or " +
            "produce openapi.yaml, event_schema.json, voice_signal_schema.json, and " +
            "call_bridge_schema.json at the repository root some other way.",
        );
        throw error;
      }
    }
    if (fingerprint !== null) {
      recordFingerprint(fingerprint);
    }
  }
  await mkdir(outDir, { recursive: true });
  await Promise.all([
    generateOpenApi(),
    generateEvents(),
    generateVoiceSignal(),
    generateCallBridge(),
  ]);
  console.log(
    `codegen: wrote openapi.ts, limits.ts, events.ts, event_schema.json, voiceSignal.ts, callTiming.ts, callBridge.ts to ${outDir}`,
  );
}

main().catch((error: unknown) => {
  console.error(error);
  process.exitCode = 1;
});
