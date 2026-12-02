// electron-builder's `mac.sign` hook: its own signing (@electron/osx-sign, with the options it
// builds from `electron-builder.yml`), told to give a signature of its own only to each piece of
// code, once.
//
// osx-sign signs every file its `isbinaryfile` test calls binary, which is every file that is not
// text: Electron's locale `.pak` files, `icudtl.dat`, its V8 snapshots. Only Mach-O code carries a
// signature in itself; on anything else `codesign` writes one to extended attributes, which
// nothing inside a bundle reads, since the signature of the bundle or framework around a file
// seals its contents already (its `_CodeSignature/CodeResources`). It also walks into directories
// through symbolic links (a framework's `Versions/Current` and its top-level links), reaching the
// same files again by other paths. With a timestamp asked of Apple for each, that made signing
// take most of twenty minutes. So a file is passed over unless its first bytes are a Mach-O or
// universal header and it is reached by its own path; directories (the app, its frameworks and
// helper apps) are left to `signIgnore` and osx-sign.
import { closeSync, openSync, readSync, realpathSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { relative } from "node:path";

// osx-sign is electron-builder's dependency, not this package's: resolved through
// electron-builder, it is the version electron-builder was released with.
const fromBuilder = createRequire(createRequire(import.meta.url).resolve("electron-builder"));
const fromLib = createRequire(fromBuilder.resolve("app-builder-lib"));
const { signAsync } = fromLib("@electron/osx-sign");

// The first four bytes, read big-endian: MH_MAGIC and MH_MAGIC_64 in either byte order, then
// FAT_MAGIC and FAT_MAGIC_64 (universal binaries) in either.
const MACH_O_MAGICS = new Set([
  0xfeedface, 0xcefaedfe, 0xfeedfacf, 0xcffaedfe, 0xcafebabe, 0xbebafeca, 0xcafebabf, 0xbfbafeca,
]);

function isMachO(file) {
  const header = Buffer.alloc(4);
  const fd = openSync(file, "r");
  try {
    return readSync(fd, header, 0, 4, 0) === 4 && MACH_O_MAGICS.has(header.readUInt32BE(0));
  } finally {
    closeSync(fd);
  }
}

// What electron-builder retries its own signing with: a timestamp from Apple sometimes fails.
const RETRIES = 3;
const RETRY_MILLIS = 5000;

export default async function signMac(opts) {
  const app = realpathSync(opts.app);
  const ignoredByConfig = opts.ignore;
  const ignore = (file) => {
    if (ignoredByConfig?.(file)) {
      return true;
    }
    if (statSync(file).isDirectory()) {
      return false;
    }
    // Reached through a link inside the bundle: the file itself is reached by its own path too.
    if (relative(app, realpathSync(file)) !== relative(opts.app, file)) {
      return true;
    }
    return !isMachO(file);
  };
  for (let attempt = 0; ; attempt++) {
    try {
      return await signAsync({ ...opts, ignore });
    } catch (error) {
      if (attempt === RETRIES) {
        throw error;
      }
      console.warn(`signing failed, retrying: ${error.message}`);
      await new Promise((resolve) => setTimeout(resolve, RETRY_MILLIS * (attempt + 1)));
    }
  }
}
