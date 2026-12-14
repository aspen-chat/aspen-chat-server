// The shell page's script: it makes the view's iframe from the config the helper wrote into the
// page, and for a plugin's view joins the bridge (`bridge.js`) to the helper, which answers
// requests to this page's own origin only from this page. The helper reaches the page by
// running `aspenShell.post` and `aspenShell.enter` here.
"use strict";

(() => {
  const config = JSON.parse(document.getElementById("aspen-frame").textContent);
  let bridge = null;
  let frame = null;
  // Each message to the helper waits for the one before, so the app hears them in order.
  let queue = Promise.resolve();
  const tell = (path, body) => {
    queue = queue
      .then(() => fetch(path, { method: "POST", body, cache: "no-store" }))
      .catch(() => undefined);
  };

  globalThis.aspenShell = {
    post(message) {
      bridge?.post(message);
    },
    // The view was entered by keyboard: the frame takes the focus, and the page's own order
    // takes it on from there.
    enter() {
      frame?.focus();
    },
  };

  document.addEventListener("DOMContentLoaded", () => {
    frame = document.createElement("iframe");
    frame.title = config.title;
    frame.setAttribute("sandbox", config.sandbox);
    if (config.allow !== null) {
      frame.setAttribute("allow", config.allow);
    }
    frame.referrerPolicy = config.referrerPolicy;
    if (config.kind === "pluginView") {
      bridge = globalThis.aspenBridge(frame, {
        // What `hello` says is what the app holds when the frame loads, so it is asked then.
        context() {
          const request = new XMLHttpRequest();
          request.open("GET", "/context", false);
          request.send();
          return JSON.parse(request.responseText);
        },
        send(message) {
          let text;
          try {
            text = JSON.stringify(message);
          } catch {
            return;
          }
          if (text !== undefined) {
            tell("/bridge", text);
          }
        },
        left() {
          tell("/left", "");
        },
      });
    }
    // Every listener is in place before the frame begins to load.
    frame.src = config.src;
    document.body.append(frame);
  });
})();
