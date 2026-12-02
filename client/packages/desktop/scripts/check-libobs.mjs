// Checks that a package carries the OBS Project's files exactly as `fetch-libobs.mjs` fetched
// them, every one the helper needs, so each still carries the signature the OBS Project gave it
// (see `fetch-libobs.mjs` for why that matters). A file that differs has been signed again or
// otherwise rewritten on its way into the package. It also fails a package that lacks a module
// the helper loads (`WINDOWS_MODULES` and `MAC_MODULES` in its `obs/startup.rs`, read from the
// source): the helper skips a module that is not there, and its sources or encoder are then
// simply absent.
//
// It is electron-builder's `afterPack` hook (this module's default export). On Windows it checks
// `libobs/` and the GPU encoders' test programs beside the helper (`obs-*-test.exe`), each of which
// must be there, or the encoder whose module runs it silently never appears. On macOS it checks
// what the app's `Contents/Frameworks` and `Contents/PlugIns` hold of the architecture's fetched
// `Frameworks` and `PlugIns`; electron-builder signs a Mac app after packing it, so a signed build
// checks them again once it has (`check-libobs-signed.mjs`, the `afterSign` hook, which
// electron-builder skips when it signs nothing).
import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, readFileSync, readlinkSync } from "node:fs";
import { join, relative } from "node:path";

const native = join(import.meta.dirname, "..", "native");
const startup = join(native, "capture", "src", "obs", "startup.rs");

function sha256(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

/** Every file and symbolic link under `directory`, as paths relative to it. */
function entriesUnder(directory) {
  return readdirSync(directory, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() || entry.isSymbolicLink())
    .map((entry) => relative(directory, join(entry.parentPath, entry.name)));
}

/**
 * What one entry is, to compare a copy with its original by: a file's contents, or where a
 * symbolic link points (a framework's `Versions/Current` and the like).
 */
function fingerprint(path) {
  return lstatSync(path).isSymbolicLink() ? `link:${readlinkSync(path)}` : sha256(path);
}

/**
 * The modules the helper loads on one platform: the names in the `name` list of its
 * `obs/startup.rs` (`WINDOWS_MODULES`, `MAC_MODULES`). Throws when the list is not found as it
 * is declared there, rather than checking nothing.
 */
export function helperModules(source, name) {
  const list = new RegExp(`^const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\];\\r?$`, "m").exec(source);
  const names =
    list === null ? [] : [...list[1].matchAll(/"([^"]+)"/g)].map(([, module]) => module);
  if (names.length === 0) {
    throw new Error(`${startup} no longer declares ${name} the way check-libobs.mjs reads it`);
  }
  return names;
}

/** Fails when any pair's copy is missing or differs from its original. */
function compare(pairs, rewritten) {
  const missing = pairs.filter(([original, copy]) => !existsSync(original) || !existsSync(copy));
  if (missing.length > 0) {
    throw new Error(
      `packaged OBS files and the fetched ones do not match up: ` +
        `${missing.map(([, , label]) => label).join(", ")}. Run pnpm fetch:libobs and package again.`,
    );
  }
  const changed = pairs.filter(([original, copy]) => fingerprint(original) !== fingerprint(copy));
  if (changed.length > 0) {
    throw new Error(
      `packaging changed the OBS Project's files, which must ship as fetched: ` +
        `${changed.map(([, , label]) => label).join(", ")}. ${rewritten}`,
    );
  }
}

function checkWindows(context) {
  const fetched = join(native, "libobs");
  const resources = join(context.appOutDir, "resources");
  const packaged = join(resources, "libobs");
  const files = entriesUnder(packaged);
  if (!files.includes("VERSION")) {
    throw new Error(`${packaged} holds no libobs; run pnpm fetch:libobs before packaging`);
  }
  const unpackaged = helperModules(readFileSync(startup, "utf8"), "WINDOWS_MODULES").filter(
    (name) => !files.includes(join("obs-plugins", "64bit", `${name}.dll`)),
  );
  if (unpackaged.length > 0) {
    throw new Error(
      `the helper loads OBS modules the package lacks: ${unpackaged.join(", ")}. ` +
        `Add them to MODULES in fetch-libobs.mjs, run pnpm fetch:libobs, and package again.`,
    );
  }
  // Each packaged file against the one fetched, by its path under `libobs/`, and each test
  // program fetched against the one packaged beside the helper.
  const pairs = files.map((file) => [join(fetched, file), join(packaged, file), `libobs/${file}`]);
  const programs = readdirSync(native).filter((file) => /^obs-.*-test\.exe$/.test(file));
  if (programs.length === 0) {
    throw new Error(`${native} holds no encoder test programs; run pnpm fetch:libobs again`);
  }
  for (const program of programs) {
    pairs.push([join(native, program), join(resources, program), program]);
  }
  compare(
    pairs,
    "If electron-builder signed them, add them to win.signExts in electron-builder.yml.",
  );
}

/** Electron's names for the architectures electron-builder numbers (its `Arch` enum). */
const ELECTRON_ARCH = { 1: "x64", 3: "arm64" };

/** The Mac app's packaged OBS files against those fetched for its architecture. */
export function checkMac(context) {
  const arch = ELECTRON_ARCH[context.arch];
  if (arch === undefined) {
    throw new Error(`no OBS Studio release for macOS is fetched for architecture ${context.arch}`);
  }
  const fetched = join(native, "libobs-mac", arch);
  if (!existsSync(fetched)) {
    throw new Error(`${fetched} holds no libobs; run pnpm fetch:libobs before packaging`);
  }
  const contents = join(
    context.appOutDir,
    `${context.packager.appInfo.productFilename}.app`,
    "Contents",
  );
  const unpackaged = helperModules(readFileSync(startup, "utf8"), "MAC_MODULES").filter(
    (name) => !existsSync(join(contents, "PlugIns", `${name}.plugin`)),
  );
  if (unpackaged.length > 0) {
    throw new Error(
      `the helper loads OBS modules the package lacks: ${unpackaged.join(", ")}. ` +
        `Run pnpm fetch:libobs and package again.`,
    );
  }
  const pairs = ["Frameworks", "PlugIns"].flatMap((directory) =>
    entriesUnder(join(fetched, directory)).map((entry) => [
      join(fetched, directory, entry),
      join(contents, directory, entry),
      `${directory}/${entry}`,
    ]),
  );
  compare(
    pairs,
    "If electron-builder signed them, add them to mac.signIgnore in electron-builder.yml.",
  );
}

export default function checkLibobs(context) {
  if (context.electronPlatformName === "win32") {
    checkWindows(context);
  } else if (context.electronPlatformName === "darwin") {
    checkMac(context);
  }
}
