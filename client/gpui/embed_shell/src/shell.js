// The shell page's script: it makes the view's iframe from the config written into the page, and
// for a plugin's view joins the bridge (`bridge.js`) to the host through `aspenHost.send`, which
// the host's transport script defines before this runs. The host reaches the page by running
// `aspenShell.receive` here with a message `ToShell` in `lib.rs` describes.
"use strict";

(() => {
  const config = JSON.parse(document.getElementById("aspen-frame").textContent);
  const host = globalThis.aspenHost;
  // The person's own faces, each with its file as the bytes a page registers it from.
  const read = (faces) =>
    faces.map((face) => ({ ...face, data: Uint8Array.fromBase64(face.data).buffer }));
  // The theme a plugin's view is handed names those faces, whose files come apart from it.
  const dressed = (theme) =>
    theme?.fonts ? { ...theme, fonts: { ...theme.fonts, faces } } : theme;
  let faces = read(config.faces);
  let context = config.context;
  let bridge = null;
  let frame = null;
  const tell = (message) => {
    let text;
    try {
      text = JSON.stringify(message);
    } catch {
      return;
    }
    host.send(text);
  };

  globalThis.aspenShell = {
    receive(message) {
      switch (message.type) {
        case "post":
          bridge?.post(
            message.message.type === "theme"
              ? { ...message.message, theme: dressed(message.message.theme) }
              : message.message,
          );
          return;
        case "faces":
          faces = read(message.faces);
          return;
        case "context":
          context = message.context;
          return;
        case "enter":
          frame?.focus();
          return;
        default:
          // A message from an app newer than this page is not one it can act on.
          return;
      }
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
        context: () =>
          context?.theme ? { ...context, theme: dressed(context.theme) } : context,
        // A message that is not JSON (`undefined`, a function) is posted as nothing, which the
        // app does not read as a message.
        send(message) {
          tell({ type: "bridge", message });
        },
        left() {
          tell({ type: "left" });
        },
      });
    }
    // Every listener is in place before the frame begins to load. A written frame (a mail) is
    // given its document rather than an address.
    if (config.srcdoc !== null) {
      frame.srcdoc = config.srcdoc;
    } else {
      frame.src = config.src;
    }
    document.body.append(frame);
  });
})();
