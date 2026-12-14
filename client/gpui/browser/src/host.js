// The helper's transport for the shell page (`aspen_embed_shell`): each message the shell has for
// the app is a POST to the shell's own origin, which the helper answers only for the view's main
// frame. Each waits for the one before, so the app hears them in order.
"use strict";

(() => {
  let queue = Promise.resolve();
  globalThis.aspenHost = {
    send(text) {
      queue = queue
        .then(() => fetch("/host", { method: "POST", body: text, cache: "no-store" }))
        .catch(() => undefined);
    },
  };
})();
