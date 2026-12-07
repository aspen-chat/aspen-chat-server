// Fetches the libobs the Windows and macOS builds ship: the OBS Project's own release, pinned by
// version and checksum, with its files kept exactly as signed.
//
//   node scripts/fetch-libobs.mjs            # this machine's platform
//   node scripts/fetch-libobs.mjs --windows  # Windows's, on any platform
//   node scripts/fetch-libobs.mjs --mac      # macOS's, on a Mac (it mounts the release's dmgs)
//
// Windows (`native/libobs/`, gitignored): the files are kept as signed because the game hook it
// injects (`graphics-hook64.dll`, with `inject-helper64.exe` and
// `get-graphics-offsets64.exe`) is whitelisted by anti-cheat systems and tolerated by antivirus
// software by that signature, which a build of our own would not carry. From the release zip:
// `obs.dll` and the libraries it and the seven modules the helper loads need (ffmpeg, x264,
// pthreads, zlib, the Direct3D and WinRT graphics modules, and the rest of `bin/64bit` short of
// the OBS application, Qt, scripting, and the debug symbols), the modules themselves
// (`obs-plugins/64bit`), and their data (`data/libobs`, `data/obs-plugins/<module>`, the hook
// files among them). Linking the helper against `obs.dll` takes an import library, written here
// from the DLL's export table (`obs.def`, then `obs.lib` by MSVC's `lib` or LLVM's
// `llvm-dlltool`, whichever is found), and headers, which the source archive of the same tag
// provides (`include/`, with `obsconfig.h` written from its template). The helper's build
// script finds all of it without being told. The three test programs the GPU encoder modules
// run go beside the helper instead (`native/`): libobs looks for them beside the executable that
// loaded it, and the installer lays them beside the helper the same way. The hook and the
// `win-capture` module share a versioned interface, so everything comes from the one release.
//
// macOS (`native/libobs-mac/`, gitignored): for each architecture, as Electron names them
// (`arm64`, `x64`), the release's dmg for it is mounted and copied from with `ditto`, which keeps
// each file's signature, its symbolic links, and its extended attributes: into `<arch>/PlugIns`
// the modules the helper loads on macOS (`MAC_MODULES` in its `obs/startup.rs`, read from the
// source), and into `<arch>/Frameworks` `libobs.framework`, the OpenGL graphics module, and every
// library of OBS's own that they need, followed through their `@rpath` load commands. The app
// lays both out as OBS Studio's bundle does, beside the helper in `Contents/MacOS`, since OBS's
// modules find their libraries at `@executable_path/../Frameworks`. The headers are the same
// tag's source's, with SIMD Everywhere's (`include/simde`), which they include on every
// compiler but MSVC, at the version OBS's macOS dependencies pin.

import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { spawnSync } from "node:child_process";
import { inflateRawSync } from "node:zlib";
import { helperModules } from "./check-libobs.mjs";

const OBS_VERSION = "32.2.2";
const RELEASES = `https://github.com/obsproject/obs-studio/releases/download/${OBS_VERSION}`;
const RELEASE_URL = `${RELEASES}/OBS-Studio-${OBS_VERSION}-Windows-x64.zip`;
const RELEASE_SHA256 = "4d6e40e3ab155f56b30de517380566a206d74b63cdf5ad49aa596924768f97e1";
/** The macOS releases, by the architecture names Electron gives them. */
const MAC_RELEASES = {
  arm64: {
    file: `OBS-Studio-${OBS_VERSION}-macOS-Apple.dmg`,
    sha256: "920d6f26703d2df6e4085bd3c1cbed30488325084136c7a6e9e37021fbd6aaf7",
  },
  x64: {
    file: `OBS-Studio-${OBS_VERSION}-macOS-Intel.dmg`,
    sha256: "f8d8afe3dffdc86efa0698c02ff0c997866bac3e6208ddaf56d37108baacf197",
  },
};
const SOURCE_URL = `https://github.com/obsproject/obs-studio/archive/refs/tags/${OBS_VERSION}.zip`;
/** SIMD Everywhere, as `deps.macos/80-simde.zsh` of the obs-deps tag `sources.json` names pins it. */
const SIMDE_COMMIT = "71fd833d9666141edcd1d3c109a80e228303d8d7";
const SIMDE_URL = `https://github.com/simd-everywhere/simde/archive/${SIMDE_COMMIT}.zip`;
const SIMDE_SHA256 = "816dbecb155126c4f412e112d1e3492c92d176aaab0932b9ffe8607ffb15e6e4";

// What the GPL and the MPL oblige whoever ships these files to offer: the source of OBS Studio
// and of the copyleft libraries its release is built with, which `sources.json` names under `obs`
// and the publish job mirrors beside the installer (`src/release/storage.ts`). That list is of one
// release's dependencies, read from its obs-deps tag, so a new release cannot be fetched until it
// is read again for the new one.
const sourcesFor = JSON.parse(readFileSync(join(import.meta.dirname, "..", "sources.json"), "utf8"))
  .obs.version;
if (sourcesFor !== OBS_VERSION) {
  throw new Error(
    `sources.json lists the sources of OBS Studio ${sourcesFor}, but this fetches ${OBS_VERSION}: read the new release's obs-deps tag (its CMakePresets.json names it) for the copyleft libraries it builds, and list their sources at the versions it pins`,
  );
}

/**
 * The modules the helper loads that Windows has (`WINDOWS_MODULES` in its `obs/startup.rs`).
 * `check-libobs.mjs` fails a package lacking one the helper names there, so a module added to
 * the helper and not here cannot ship missing.
 */
const MODULES = [
  "obs-nvenc",
  "obs-qsv11",
  "obs-x264",
  "obs-ffmpeg",
  "image-source",
  "win-wasapi",
  "win-capture",
  "obs-filters",
];
/**
 * The programs `obs-nvenc`, `obs-qsv11`, and `obs-ffmpeg` (AMD's encoder) run as they load to
 * ask the GPU what it encodes, each registering its encoder only on a good answer. libobs runs
 * them from beside the executable that loaded it, the helper, so they are written to `native/`
 * beside it rather than into `native/libobs`.
 */
const TEST_PROGRAMS = ["obs-nvenc-test.exe", "obs-qsv-test.exe", "obs-amf-test.exe"];
/**
 * What in `bin/64bit` is not a library the helper's process needs: the OBS application and its
 * tools (the encoders' test programs among them, which go beside the helper instead), Qt and its
 * plugin folders, the frontend and scripting libraries, the OpenGL graphics module (Direct3D is
 * used), and the debug symbols.
 */
const NOT_NEEDED =
  /^(obs64|obs-.*-test|obs-ffmpeg-mux)\.exe$|^Qt6|\/|^obs-frontend-api|^obs-scripting|^lua51|^libobs-opengl|\.pdb$/;

const desktop = dirname(import.meta.dirname);
const out = join(desktop, "native", "libobs");
const macOut = join(desktop, "native", "libobs-mac");
const cache = join(desktop, "native", "libobs-cache");

async function download(url, name, sha256) {
  mkdirSync(cache, { recursive: true });
  const path = join(cache, name);
  if (!existsSync(path)) {
    console.log(`downloading ${url}`);
    writeFileSync(path, await fetchBytes(url));
  }
  checkDigest(path, name, sha256);
  return readFileSync(path);
}

/** How many times a download is tried before its failure is reported. */
const DOWNLOAD_ATTEMPTS = 4;

/**
 * The body at `url`, tried again after a dropped connection or a server's error, which GitHub's
 * release downloads give now and then; any other answer is reported at once.
 */
async function fetchBytes(url) {
  for (let attempt = 1; ; attempt++) {
    let response;
    let failure;
    try {
      response = await fetch(url, { redirect: "follow" });
      if (response.ok) {
        return Buffer.from(await response.arrayBuffer());
      }
    } catch (error) {
      failure = new Error(`${url}: ${error.message}`, { cause: error });
    }
    if (failure === undefined) {
      failure = new Error(`${url}: ${response.status} ${response.statusText}`);
      if (response.status < 500) {
        throw failure;
      }
    }
    if (attempt === DOWNLOAD_ATTEMPTS) {
      throw failure;
    }
    const seconds = 5 * 2 ** (attempt - 1);
    console.log(`${failure.message}; trying again in ${seconds} s`);
    await new Promise((resolve) => setTimeout(resolve, seconds * 1000));
  }
}

/** Removes and refuses a downloaded file that is not the one pinned; `null` pins nothing. */
function checkDigest(path, name, sha256) {
  const data = readFileSync(path);
  if (sha256 !== null) {
    const digest = createHash("sha256").update(data).digest("hex");
    if (digest !== sha256) {
      rmSync(path);
      throw new Error(
        `${name} is not the file pinned here (SHA-256 ${digest}); it has been removed`,
      );
    }
  }
}

/** The entries of a zip archive, by name, each able to give its bytes. */
function zipEntries(data) {
  // The end of central directory record, found from the end past any comment.
  let eocd = -1;
  for (let i = data.length - 22; i >= Math.max(0, data.length - 65557); i--) {
    if (data.readUInt32LE(i) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) {
    throw new Error("not a zip archive");
  }
  const count = data.readUInt16LE(eocd + 10);
  let offset = data.readUInt32LE(eocd + 16);
  const entries = new Map();
  for (let i = 0; i < count; i++) {
    if (data.readUInt32LE(offset) !== 0x02014b50) {
      throw new Error("corrupt central directory");
    }
    const method = data.readUInt16LE(offset + 10);
    const compressed = data.readUInt32LE(offset + 20);
    const nameLength = data.readUInt16LE(offset + 28);
    const extraLength = data.readUInt16LE(offset + 30);
    const commentLength = data.readUInt16LE(offset + 32);
    const local = data.readUInt32LE(offset + 42);
    const name = data.toString("utf8", offset + 46, offset + 46 + nameLength);
    entries.set(name, () => {
      const n = data.readUInt16LE(local + 26);
      const e = data.readUInt16LE(local + 28);
      const start = local + 30 + n + e;
      const raw = data.subarray(start, start + compressed);
      if (method === 0) {
        return Buffer.from(raw);
      }
      if (method === 8) {
        return inflateRawSync(raw);
      }
      throw new Error(`${name}: compression method ${method} is not handled`);
    });
    offset += 46 + nameLength + extraLength + commentLength;
  }
  return entries;
}

function extract(entries, into, keep, rename) {
  let files = 0;
  for (const [name, read] of entries) {
    if (name.endsWith("/") || !keep(name)) {
      continue;
    }
    const target = join(into, rename(name));
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, read());
    files += 1;
  }
  return files;
}

/** The names `obs.dll` exports, from its export table, as a module definition file. */
function exportsOf(dll) {
  const pe = dll.readUInt32LE(0x3c);
  const sections = dll.readUInt16LE(pe + 6);
  const optionalSize = dll.readUInt16LE(pe + 20);
  const magic = dll.readUInt16LE(pe + 24);
  const directories = pe + 24 + (magic === 0x20b ? 112 : 96);
  const exportRva = dll.readUInt32LE(directories);
  const table = pe + 24 + optionalSize;
  const toOffset = (rva) => {
    for (let i = 0; i < sections; i++) {
      const section = table + i * 40;
      const virtual = dll.readUInt32LE(section + 12);
      const size = Math.max(dll.readUInt32LE(section + 8), dll.readUInt32LE(section + 16));
      if (rva >= virtual && rva < virtual + size) {
        return rva - virtual + dll.readUInt32LE(section + 20);
      }
    }
    throw new Error(`RVA ${rva} is in no section`);
  };
  const directory = toOffset(exportRva);
  const names = dll.readUInt32LE(directory + 24);
  const nameTable = toOffset(dll.readUInt32LE(directory + 32));
  const exported = [];
  for (let i = 0; i < names; i++) {
    const at = toOffset(dll.readUInt32LE(nameTable + i * 4));
    const end = dll.indexOf(0, at);
    exported.push(dll.toString("ascii", at, end));
  }
  return `LIBRARY obs.dll\nEXPORTS\n${exported.map((name) => `    ${name}`).join("\n")}\n`;
}

/**
 * MSVC's `lib.exe` as Visual Studio's own locator finds it, for a shell that is not a developer
 * prompt and so has no `lib` on its `PATH`. `vswhere` is at this path wherever Visual Studio or
 * its Build Tools are installed.
 */
function installedMsvcLib() {
  const vswhere = join(
    process.env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)",
    "Microsoft Visual Studio",
    "Installer",
    "vswhere.exe",
  );
  const found = spawnSync(
    vswhere,
    [
      "-latest",
      "-products",
      "*",
      "-requires",
      "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
      "-find",
      "VC\\Tools\\MSVC\\**\\bin\\Hostx64\\x64\\lib.exe",
    ],
    { encoding: "utf8" },
  );
  if (found.status !== 0) return [];
  // One line per toolset installed; any of them writes an import library.
  return found.stdout.split(/\r?\n/).filter((line) => line.trim() !== "");
}

/** Makes `obs.lib` from `obs.def` with whichever tool is at hand; says so when none is. */
function importLibrary() {
  const def = join(out, "obs.def");
  const lib = join(out, "obs.lib");
  const libArgs = ["/nologo", `/def:${def}`, "/machine:x64", `/out:${lib}`];
  const attempts = [
    ["lib", libArgs],
    ...installedMsvcLib().map((tool) => [tool, libArgs]),
    ["llvm-dlltool", ["-m", "i386:x86-64", "-d", def, "-l", lib]],
    ["C:\\Program Files\\LLVM\\bin\\llvm-dlltool.exe", ["-m", "i386:x86-64", "-d", def, "-l", lib]],
  ];
  for (const [tool, args] of attempts) {
    const result = spawnSync(tool, args, { stdio: "pipe" });
    if (result.status === 0 && existsSync(lib)) {
      console.log(`wrote obs.lib with ${tool}`);
      return true;
    }
  }
  console.log(
    "no `lib` (MSVC) or `llvm-dlltool` (LLVM) found; obs.lib was not written, so the helper cannot link until Visual Studio's C++ tools or LLVM are installed and this runs again",
  );
  return false;
}

/**
 * The headers: the libobs directory of the same tag's source, with the config header its build
 * would have written, naming `pluginDir` and `dataDir` as the defaults.
 */
async function writeHeaders(include, pluginDir, dataDir) {
  const source = zipEntries(
    await download(SOURCE_URL, `obs-studio-${OBS_VERSION}-source.zip`, null),
  );
  const prefix = `obs-studio-${OBS_VERSION}/libobs/`;
  const headers = extract(
    source,
    include,
    (name) => name.startsWith(prefix) && /\.(h|hpp|inc)$/.test(name),
    (name) => name.slice(prefix.length),
  );
  const escape = (path) => path.replace(/\\/g, "\\\\");
  writeFileSync(
    join(include, "obsconfig.h"),
    [
      "#pragma once",
      `#define OBS_DATA_PATH "${escape(dataDir)}"`,
      `#define OBS_PLUGIN_PATH "${escape(pluginDir)}"`,
      `#define OBS_PLUGIN_DESTINATION "${escape(pluginDir)}"`,
      "#define OBS_RELEASE_CANDIDATE 0",
      "#define OBS_BETA 0",
      "",
    ].join("\n"),
  );
  console.log(`kept ${headers} headers`);
}

async function fetchWindows() {
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });

  const release = zipEntries(
    await download(RELEASE_URL, `OBS-Studio-${OBS_VERSION}-Windows-x64.zip`, RELEASE_SHA256),
  );
  const modules = new Set(MODULES);
  const kept = extract(
    release,
    out,
    (name) =>
      (name.startsWith("bin/64bit/") && !NOT_NEEDED.test(name.slice("bin/64bit/".length))) ||
      MODULES.some((module) => name === `obs-plugins/64bit/${module}.dll`) ||
      name.startsWith("data/libobs/") ||
      (name.startsWith("data/obs-plugins/") &&
        modules.has(name.split("/")[2]) &&
        !name.endsWith(".pdb")),
    (name) => name,
  );
  console.log(`kept ${kept} files of OBS Studio ${OBS_VERSION}`);
  const native = dirname(out);
  for (const file of readdirSync(native)) {
    if (/^obs-.*-test\.exe$/.test(file)) {
      rmSync(join(native, file));
    }
  }
  for (const program of TEST_PROGRAMS) {
    const read = release.get(`bin/64bit/${program}`);
    if (read === undefined) {
      throw new Error(`${program} is not in the release`);
    }
    writeFileSync(join(native, program), read());
  }
  console.log(`wrote ${TEST_PROGRAMS.join(", ")} beside the helper`);
  writeFileSync(join(out, "obs.def"), exportsOf(readFileSync(join(out, "bin/64bit/obs.dll"))));
  await writeHeaders(join(out, "include"), join(out, "obs-plugins", "64bit"), join(out, "data"));
  writeFileSync(join(out, "VERSION"), `${OBS_VERSION}\n`);
  importLibrary();
  console.log(`libobs ${OBS_VERSION} is in ${out}`);
}

function run(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8" });
  if (result.error !== undefined) {
    throw new Error(`${command}: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} failed: ${result.stderr.trim()}`);
  }
  return result.stdout;
}

/**
 * The bundle-relative paths, under `Frameworks`, of the libraries `binary` loads through its
 * rpath: `@rpath/libavcodec.dylib` is `libavcodec.dylib`, `@rpath/libobs.framework/Versions/A/libobs`
 * is `libobs.framework`. What the system provides (an absolute path) is left out; a library
 * named relative to the executable or the loader is not how OBS's bundle names them, and is
 * refused rather than guessed at.
 */
export function rpathLibraries(otoolOutput) {
  const libraries = [];
  // The first line names the file; each line after names one library it loads.
  for (const line of otoolOutput.split("\n").slice(1)) {
    const name = line.trim().split(" (compatibility")[0];
    if (name === "" || name.startsWith("/")) {
      continue;
    }
    if (!name.startsWith("@rpath/")) {
      throw new Error(`a library of OBS's is loaded as ${name}, which this script does not follow`);
    }
    libraries.push(name.slice("@rpath/".length).split("/")[0]);
  }
  return libraries;
}

/** The Mach-O file of a framework, a plugin bundle, or a library, by its bundle-relative path. */
function binaryOf(contents, item) {
  if (item.endsWith(".framework")) {
    return join(contents, "Frameworks", item, item.slice(0, -".framework".length));
  }
  if (item.endsWith(".plugin")) {
    return join(contents, "PlugIns", item, "Contents", "MacOS", item.slice(0, -".plugin".length));
  }
  return join(contents, "Frameworks", item);
}

/**
 * What of `OBS.app/Contents` the helper needs: the modules it loads, as bundles under
 * `PlugIns`, and under `Frameworks` libobs, its OpenGL graphics module, and every library those
 * load through their rpath, followed until none is new.
 */
function macClosure(contents, modules) {
  const plugins = modules.map((module) => `${module}.plugin`);
  const frameworks = new Set(["libobs.framework", "libobs-opengl.dylib"]);
  const pending = [...plugins, ...frameworks];
  while (pending.length > 0) {
    const item = pending.pop();
    const binary = binaryOf(contents, item);
    if (!existsSync(binary)) {
      throw new Error(`OBS Studio ${OBS_VERSION}'s bundle has no ${item}`);
    }
    for (const library of rpathLibraries(run("otool", ["-L", binary]))) {
      if (!frameworks.has(library)) {
        frameworks.add(library);
        pending.push(library);
      }
    }
  }
  return { plugins, frameworks: [...frameworks].sort() };
}

async function fetchMac() {
  if (process.platform !== "darwin") {
    throw new Error("macOS's libobs is copied from the release's dmgs, which only a Mac can mount");
  }
  const startup = readFileSync(
    join(desktop, "native", "capture", "src", "obs", "startup.rs"),
    "utf8",
  );
  const modules = helperModules(startup, "MAC_MODULES");
  rmSync(macOut, { recursive: true, force: true });
  mkdirSync(macOut, { recursive: true });
  for (const [arch, release] of Object.entries(MAC_RELEASES)) {
    await download(`${RELEASES}/${release.file}`, release.file, release.sha256);
    const mount = mkdtempSync(join(tmpdir(), "aspen-obs-"));
    run("hdiutil", [
      "attach",
      "-nobrowse",
      "-readonly",
      "-noautoopen",
      "-mountpoint",
      mount,
      join(cache, release.file),
    ]);
    try {
      const contents = join(mount, "OBS.app", "Contents");
      const { plugins, frameworks } = macClosure(contents, modules);
      for (const plugin of plugins) {
        run("ditto", [join(contents, "PlugIns", plugin), join(macOut, arch, "PlugIns", plugin)]);
      }
      for (const framework of frameworks) {
        run("ditto", [
          join(contents, "Frameworks", framework),
          join(macOut, arch, "Frameworks", framework),
        ]);
      }
      console.log(`${arch}: ${plugins.join(", ")}; ${frameworks.join(", ")}`);
    } finally {
      run("hdiutil", ["detach", mount]);
      rmSync(mount, { recursive: true, force: true });
    }
  }
  const include = join(macOut, "include");
  await writeHeaders(include, "", "");
  const simde = zipEntries(await download(SIMDE_URL, `simde-${SIMDE_COMMIT}.zip`, SIMDE_SHA256));
  const simdePrefix = `simde-${SIMDE_COMMIT}/simde/`;
  extract(
    simde,
    include,
    (name) => name.startsWith(simdePrefix) && name.endsWith(".h"),
    (name) => join("simde", name.slice(simdePrefix.length)),
  );
  writeFileSync(join(macOut, "VERSION"), `${OBS_VERSION}\n`);
  console.log(`libobs ${OBS_VERSION} for macOS is in ${macOut}`);
}

async function main() {
  const platform = process.argv.includes("--mac")
    ? "mac"
    : process.argv.includes("--windows")
      ? "windows"
      : process.platform === "darwin"
        ? "mac"
        : "windows";
  await (platform === "mac" ? fetchMac() : fetchWindows());
}

if (process.argv[1] === import.meta.filename) {
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
