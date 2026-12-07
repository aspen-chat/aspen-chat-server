import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, it } from "node:test";
import { ENTRY_BYTES, LOG_FILE_BYTES, RollingLog, entry } from "./rollingLog.ts";

const AT = new Date(Date.UTC(2026, 11, 6, 14, 3, 27, 418));

void describe("entry", () => {
  void it("stamps the time in UTC, the source, and the level", () => {
    assert.equal(
      entry(AT, "capture", "info", "encoding with obs_x264").toString(),
      "2026-12-06T14:03:27.418Z capture info: encoding with obs_x264\n",
    );
  });

  void it("indents a message's later lines, whatever ends them", () => {
    assert.equal(
      entry(AT, "main", "error", "Error: no\r\n    at a\rat b\nat c").toString(),
      "2026-12-06T14:03:27.418Z main error: Error: no\n        at a\n    at b\n    at c\n",
    );
  });

  void it("keeps an entry of exactly the limit whole", () => {
    const prefix = entry(AT, "page", "warn", "").length;
    const text = "x".repeat(ENTRY_BYTES - prefix);
    const written = entry(AT, "page", "warn", text);
    assert.equal(written.length, ENTRY_BYTES);
    assert.ok(written.toString().endsWith("x\n"));
  });

  void it("cuts a longer entry to the limit, on a character's first byte", () => {
    // Four-byte characters, so the cut falls inside one unless it steps back.
    const written = entry(AT, "page", "error", "😀".repeat(ENTRY_BYTES));
    assert.ok(written.length <= ENTRY_BYTES);
    const text = written.toString();
    assert.ok(text.endsWith("😀 […]\n"), text.slice(-20));
    assert.ok(!text.includes("�"));
  });
});

void describe("RollingLog", () => {
  let directory: string;
  beforeEach(() => {
    directory = mkdtempSync(join(tmpdir(), "aspen-rolling-log-"));
  });
  afterEach(() => {
    rmSync(directory, { recursive: true, force: true });
  });
  const current = () => join(directory, "aspen.log");
  const previous = () => join(directory, "aspen.old.log");

  void it("makes its directory and appends to what a run before it wrote", () => {
    const nested = join(directory, "logs");
    const first = new RollingLog(nested);
    first.write(Buffer.from("one\n"));
    first.close();
    const second = new RollingLog(nested);
    second.write(Buffer.from("two\n"));
    second.close();
    assert.equal(readFileSync(join(nested, "aspen.log"), "utf8"), "one\ntwo\n");
  });

  void it("rolls before an entry would pass the limit, replacing the old file", () => {
    const log = new RollingLog(directory, 10);
    log.write(Buffer.from("aaaa\n"));
    log.write(Buffer.from("bbbb\n"));
    // Exactly at the limit: still one file.
    assert.equal(existsSync(previous()), false);
    log.write(Buffer.from("cccc\n"));
    assert.equal(readFileSync(previous(), "utf8"), "aaaa\nbbbb\n");
    assert.equal(readFileSync(current(), "utf8"), "cccc\n");
    log.write(Buffer.from("dddd\n"));
    log.write(Buffer.from("eeee\n"));
    assert.equal(readFileSync(previous(), "utf8"), "cccc\ndddd\n");
    assert.equal(readFileSync(current(), "utf8"), "eeee\n");
    log.close();
  });

  void it("rolls a file a run before it left full", () => {
    writeFileSync(current(), "x".repeat(LOG_FILE_BYTES));
    const log = new RollingLog(directory);
    log.write(Buffer.from("next\n"));
    log.close();
    assert.equal(statSync(previous()).size, LOG_FILE_BYTES);
    assert.equal(readFileSync(current(), "utf8"), "next\n");
  });

  void it("never holds more than twice the limit, however much is written", () => {
    const log = new RollingLog(directory);
    const line = entry(AT, "capture", "info", "y".repeat(ENTRY_BYTES));
    for (let index = 0; index < 1000; index += 1) {
      log.write(line);
    }
    log.close();
    assert.ok(statSync(current()).size <= LOG_FILE_BYTES);
    assert.ok(statSync(previous()).size <= LOG_FILE_BYTES);
    assert.ok(statSync(previous()).size > LOG_FILE_BYTES - ENTRY_BYTES);
  });

  void it("stops writing after a failure rather than throwing", () => {
    // A file where its directory should be: the directory cannot be made.
    const blocked = join(directory, "blocked");
    writeFileSync(blocked, "");
    const log = new RollingLog(join(blocked, "logs"));
    const writes: string[] = [];
    const stderrWrite = process.stderr.write.bind(process.stderr);
    process.stderr.write = (text: string | Uint8Array) => {
      writes.push(String(text));
      return true;
    };
    try {
      log.write(Buffer.from("one\n"));
      log.write(Buffer.from("two\n"));
    } finally {
      process.stderr.write = stderrWrite;
    }
    assert.equal(writes.length, 1);
    assert.match(writes[0] ?? "", /could not be written/);
  });
});
