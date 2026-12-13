/**
 * Which servers' code the schemas at the repository root describe. `codegen` records the
 * checkout's fingerprint beside the schemas whenever it writes them, and every run of the
 * client's `dev`, `test`, `build`, and `typecheck` compares the recorded one with the checkout's,
 * stopping when they differ (`codegen.ts`).
 */

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");

/** Where the fingerprint of the schemas at the root is kept; gitignored, as they are. */
export const fingerprintPath = resolve(repoRoot, "schemas_fingerprint.json");

/**
 * What cannot change the schemas: the client and the documentation. A checkout that differs from
 * a commit only here has that commit's schemas, which the servers and the call engine write.
 */
export const OUTSIDE_THE_SERVERS = [":(exclude)client", ":(exclude)docs", ":(exclude,glob)**/*.md"];

export interface Fingerprint {
  /** The newest commit of the checkout's history that changed the servers. */
  readonly commit: string;
  /**
   * A SHA-256 of the servers' changes since `commit` that are not committed, tracked and
   * untracked; `null` when there are none. An untracked directory git lists whole is another
   * repository (a worktree kept inside this one), whose files are not this checkout's.
   */
  readonly uncommitted: string | null;
}

export function capture(command: string, args: string[]): string {
  return execFileSync(command, args, {
    cwd: repoRoot,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    maxBuffer: 1024 * 1024 * 1024,
  });
}

/**
 * The checkout's fingerprint, or `null` where there is no git checkout to take it from (a
 * container image's build, whose context leaves `.git` out); any other failure of git propagates.
 */
export function checkoutFingerprint(): Fingerprint | null {
  try {
    capture("git", ["rev-parse", "--show-toplevel"]);
  } catch (error) {
    const { code, status } = error as { code?: unknown; status?: unknown };
    // ENOENT: no git at all; 128: git's answer outside a repository.
    if (code === "ENOENT" || status === 128) {
      return null;
    }
    throw error;
  }
  const commit = capture("git", [
    "rev-list",
    "--max-count=1",
    "HEAD",
    "--",
    ".",
    ...OUTSIDE_THE_SERVERS,
  ]).trim();
  const tracked = capture("git", [
    "diff",
    "--binary",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "HEAD",
    "--",
    ".",
    ...OUTSIDE_THE_SERVERS,
  ]);
  const untracked = capture("git", [
    "ls-files",
    "-z",
    "--others",
    "--exclude-standard",
    "--",
    ".",
    ...OUTSIDE_THE_SERVERS,
  ])
    .split("\0")
    .filter((path) => path !== "" && !path.endsWith("/"))
    .sort();
  if (tracked === "" && untracked.length === 0) {
    return { commit, uncommitted: null };
  }
  const hash = createHash("sha256").update(tracked);
  for (const path of untracked) {
    hash.update(`\0${path}\0`).update(readFileSync(resolve(repoRoot, path)));
  }
  return { commit, uncommitted: hash.digest("hex") };
}

/** The fingerprint recorded beside the schemas; `null` when none is, or it is not one. */
export function recordedFingerprint(): Fingerprint | null {
  if (!existsSync(fingerprintPath)) {
    return null;
  }
  let read: unknown;
  try {
    read = JSON.parse(readFileSync(fingerprintPath, "utf8"));
  } catch {
    return null;
  }
  if (
    typeof read === "object" &&
    read !== null &&
    "commit" in read &&
    typeof read.commit === "string" &&
    "uncommitted" in read &&
    (read.uncommitted === null || typeof read.uncommitted === "string")
  ) {
    return { commit: read.commit, uncommitted: read.uncommitted };
  }
  return null;
}

export function recordFingerprint(fingerprint: Fingerprint): void {
  writeFileSync(fingerprintPath, `${JSON.stringify(fingerprint, null, 2)}\n`);
}

function described({ commit, uncommitted }: Fingerprint): string {
  return `${commit.slice(0, 12)}${uncommitted === null ? "" : ` with uncommitted changes (${uncommitted.slice(0, 12)})`}`;
}

/**
 * Why the schemas at the root may not describe this checkout's servers, or `null` when they do,
 * or when there is nothing to compare: no checkout, or CI (`CI`), whose jobs read the schemas its
 * `servers` job wrote for the very commit they check, and whose checkouts hold files they unpack
 * there.
 */
export function staleness(): string | null {
  if ((process.env.CI ?? "") !== "") {
    return null;
  }
  const checkout = checkoutFingerprint();
  if (checkout === null) {
    return null;
  }
  const recorded = recordedFingerprint();
  if (recorded === null) {
    return (
      "the schemas at the repository root were not written by `pnpm codegen`, so whether they " +
      "describe this checkout's servers is unknown."
    );
  }
  if (recorded.commit === checkout.commit && recorded.uncommitted === checkout.uncommitted) {
    return null;
  }
  return (
    `the schemas at the repository root describe the servers as at ${described(recorded)}, ` +
    `but this checkout's servers are as at ${described(checkout)}.`
  );
}
