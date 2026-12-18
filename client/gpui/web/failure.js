// The page shown in place of the app when it cannot go on: it panicked, or never started. A panic
// in WebAssembly cannot be unwound (Rust's stable toolchain aborts there), so nothing the app had
// can be trusted to run again, and this page stands on none of it: plain elements, with the words
// the app last gave it, or those the build wrote beside it when there was no app to give any.

import { WORDS } from "./failure_words.js";

/** The words for the first of the reader's languages there are any in, as the app chooses. */
function first_words() {
  for (const tag of navigator.languages) {
    const language = tag.split("-")[0].toLowerCase();
    const lang = Object.keys(WORDS).find(
      (known) => known.toLowerCase() === tag.toLowerCase() || known === language,
    );
    if (lang) {
      return { lang, dir: "ltr", ...WORDS[lang] };
    }
  }
  return { lang: "en", dir: "ltr", ...WORDS.en };
}

/** What the page says, how it runs, and the app's colours once it has them. */
let words = first_words();
let colours = {
  surface: "Canvas",
  ink: "CanvasText",
  accent: "ButtonFace",
  accent_ink: "ButtonText",
};
let failed = false;
let hang_up = () => undefined;

/** Takes the language the app shows now: the same keys as `WORDS`, as JSON. */
export function speak(lang, rtl, json) {
  words = { lang, dir: rtl ? "rtl" : "ltr", ...JSON.parse(json) };
  document.documentElement.lang = lang;
}

/** Takes the colours the app draws in now, as CSS colours. */
export function paint(surface, ink, accent, accent_ink) {
  colours = { surface, ink, accent, accent_ink };
}

/** Has `ended` called when the app fails, to let go of what would outlive it. */
export function on_failure(ended) {
  hang_up = ended;
}

/**
 * Takes the app off the page and says why, with a button that loads it again at the same address.
 * `reason` is a key of `WORDS`. Only the first failure is shown: what is left of the app may fail
 * again and again.
 */
export function fail(reason) {
  if (failed) {
    return;
  }
  failed = true;
  try {
    hang_up();
  } catch (error) {
    console.error("the failed app did not hang up", error);
  }
  stop_timers();

  document.title = words.title;
  document.documentElement.lang = words.lang;
  const heading = element("h1", words.title, { font: "600 1.25rem system-ui", margin: "0" });
  const cause = element("p", words[reason], { margin: "0.75rem 0 1.5rem" });
  cause.id = "cause";
  const reload = element("button", words.reload, {
    font: "600 1rem system-ui",
    padding: "0.625rem 1.25rem",
    border: "1px solid transparent",
    borderRadius: "0.5rem",
    cursor: "pointer",
    color: colours.accent_ink,
    background: colours.accent,
  });
  reload.type = "button";
  reload.setAttribute("aria-describedby", cause.id);
  reload.addEventListener("click", () => window.location.reload());
  const page = element("main", undefined, {
    boxSizing: "border-box",
    minHeight: "100%",
    padding: "1.5rem",
    display: "grid",
    placeContent: "center",
    justifyItems: "center",
    textAlign: "center",
    font: "1rem/1.5 system-ui",
    textWrap: "balance",
    color: colours.ink,
    background: colours.surface,
  });
  page.dir = words.dir;
  page.append(heading, cause, reload);
  cause.style.maxWidth = "28rem";
  document.documentElement.style.colorScheme = "light dark";
  // The app hides the page's overflow and sets its cursor.
  document.body.style.overflow = "auto";
  document.body.style.cursor = "";
  document.body.replaceChildren(page);
  // Its name and what it is described by are read as it takes focus, and Enter presses it.
  reload.focus();
}

function element(tag, text, style) {
  const made = document.createElement(tag);
  if (text !== undefined) {
    made.textContent = text;
  }
  Object.assign(made.style, style);
  return made;
}

/**
 * Cancels every timer and frame the app asked for, each of which would call into what is left of
 * it. A page numbers each kind from 1 as they are asked for, so a new one's number is past all.
 */
function stop_timers() {
  for (let id = window.setTimeout(() => undefined); id > 0; id--) {
    window.clearTimeout(id);
  }
  for (let id = window.requestAnimationFrame(() => undefined); id > 0; id--) {
    window.cancelAnimationFrame(id);
  }
}

/**
 * Whether `error` came out of the app's module and left it unusable: a trap (memory ran out), or
 * the stack did. Every script on this page is the app's own.
 */
function broke_the_app(error) {
  return (
    error instanceof WebAssembly.RuntimeError ||
    error instanceof RangeError ||
    // What Firefox throws when the stack runs out.
    (typeof globalThis.InternalError === "function" && error instanceof globalThis.InternalError)
  );
}

window.addEventListener("error", (event) => {
  if (broke_the_app(event.error)) {
    fail("stopped");
  }
});
window.addEventListener("unhandledrejection", (event) => {
  if (broke_the_app(event.reason)) {
    fail("stopped");
  }
});
