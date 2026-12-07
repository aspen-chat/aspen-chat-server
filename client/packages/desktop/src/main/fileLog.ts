import { app } from "electron";
import { release } from "node:os";
import { format } from "node:util";
import { logTime } from "./logTime";
import { RollingLog, entry, type Level, type Source } from "./rollingLog";

/**
 * The app's log on disk, in Electron's logs directory for the app (`app.getPath("logs")`), kept
 * on every desktop install so a problem can be read after it happened, in a packaged app that has
 * no console. It holds the main process's console, every line the capture helper writes (its own
 * and libobs's), and the page's console warnings and errors (`createWindow` in `index.ts`). It
 * never leaves the machine. Two files of 256 KiB each, 512 KiB in all (`rollingLog.ts`).
 */

let log: RollingLog | null = null;

/**
 * Starts the file log and lays it beneath the main process's console, so everything the main
 * process and its libraries write there reaches the file too (`console.log` as `info`). Called
 * once, before anything else is logged.
 */
export function startFileLog(): void {
  if (log !== null) {
    return;
  }
  log = new RollingLog(app.getPath("logs"));
  const levels: Record<"debug" | "log" | "info" | "warn" | "error", Level> = {
    debug: "debug",
    log: "info",
    info: "info",
    warn: "warn",
    error: "error",
  };
  for (const [method, level] of Object.entries(levels) as [keyof typeof levels, Level][]) {
    const write = console[method].bind(console);
    console[method] = (...args: unknown[]) => {
      write(...args);
      log?.write(entry(new Date(), "main", level, format(...args)));
    };
  }
  app.on("will-quit", () => {
    log?.close();
  });
  logToFile(
    "main",
    "info",
    `Aspen ${app.getVersion()} started: ${process.platform} ${release()} ${process.arch}, ` +
      `Electron ${process.versions.electron}`,
  );
}

/** Writes one entry to the file alone, for what reaches the console some other way or not at all. */
export function logToFile(source: Source, level: Level, text: string): void {
  log?.write(entry(new Date(), source, level, text));
}

/**
 * A line of the capture helper's, on stderr with the time of day it arrived (so a log taken while
 * a capture misbehaves lines up with what the reader did) and in the file.
 */
export function logCaptureLine(line: string): void {
  process.stderr.write(`${logTime(new Date())} ${line}\n`);
  logToFile("capture", "info", line);
}
