import { closeSync, fstatSync, mkdirSync, openSync, renameSync, writeSync } from "node:fs";
import { join } from "node:path";
import { format } from "node:util";

/**
 * The two files of the desktop app's log on disk (`fileLog.ts`). `aspen.log` takes entries until
 * the next would carry it past its limit, when it becomes `aspen.old.log` (replacing the one
 * before) and a new `aspen.log` begins, so the two together never hold more than twice the limit,
 * and once it has rolled they hold at least the last limit's worth, less one entry.
 */

/** Each of the two files' size limit. */
export const LOG_FILE_BYTES = 256 * 1024;
/** The most one entry may take; a longer one is cut short, so no one entry empties the log. */
export const ENTRY_BYTES = 8 * 1024;

const CURRENT = "aspen.log";
const PREVIOUS = "aspen.old.log";

export type Level = "debug" | "info" | "warn" | "error";
/** Who wrote a line: the main process, the capture helper, or the page in the window. */
export type Source = "main" | "capture" | "page";

/**
 * One entry as it is written: when (UTC, to the millisecond), who, how serious, and the text,
 * whose later lines are indented beneath the first, cut to `ENTRY_BYTES` with the newline that
 * ends it.
 */
export function entry(at: Date, source: Source, level: Level, text: string): Buffer {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const body = `${at.toISOString()} ${source} ${level}: ${lines.join("\n    ")}`;
  const whole = Buffer.from(`${body}\n`);
  if (whole.length <= ENTRY_BYTES) {
    return whole;
  }
  const mark = Buffer.from(" […]\n");
  // Cut on a character's first byte, never inside the bytes of one.
  let end = ENTRY_BYTES - mark.length;
  while (end > 0 && (whole.readUInt8(end) & 0xc0) === 0x80) {
    end -= 1;
  }
  return Buffer.concat([whole.subarray(0, end), mark]);
}

/**
 * The two files in `directory`, written synchronously, so what was logged before a crash is on
 * disk. A write that fails is told once on stderr and ends the file log for this run; the
 * console goes on as before.
 */
export class RollingLog {
  readonly #directory: string;
  readonly #limit: number;
  #file: number | null = null;
  #size = 0;
  #failed = false;

  constructor(directory: string, limit = LOG_FILE_BYTES) {
    this.#directory = directory;
    this.#limit = limit;
  }

  get path(): string {
    return join(this.#directory, CURRENT);
  }

  write(bytes: Buffer): void {
    if (this.#failed) {
      return;
    }
    try {
      let file = this.#file ?? this.#open();
      if (this.#size > 0 && this.#size + bytes.length > this.#limit) {
        file = this.#roll();
      }
      writeSync(file, bytes);
      this.#size += bytes.length;
    } catch (error) {
      this.#failed = true;
      this.close();
      process.stderr.write(`the log file ${this.path} could not be written: ${format(error)}\n`);
    }
  }

  close(): void {
    if (this.#file !== null) {
      closeSync(this.#file);
      this.#file = null;
    }
  }

  #open(): number {
    mkdirSync(this.#directory, { recursive: true });
    const file = openSync(this.path, "a");
    this.#file = file;
    this.#size = fstatSync(file).size;
    return file;
  }

  #roll(): number {
    this.close();
    renameSync(this.path, join(this.#directory, PREVIOUS));
    return this.#open();
  }
}
