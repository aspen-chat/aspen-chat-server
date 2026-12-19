// The frame's side of a plugin view's bridge (spec/plugins.md, Views), for any page that puts a
// plugin's view in an iframe and passes what it hears on to an app: the GPUI client's shell page runs
// it, whichever browser hosts the shell, and so does the page of its web build (`web/start.js`).
//
// `aspenBridge(frame, host)` binds the bridge to `frame` before its `src` is set. When the frame
// first loads, it says `hello` to the frame's window with `host.context()` (what is current then)
// and one end of a `MessageChannel`, and from then on hears and speaks over that port alone:
// whatever the page posts over it goes to `host.send`, and nothing posted to the frame's window is
// heard. A later load of the frame (a link, a redirect, a reload) closes the port, since the port
// belongs to the page it was handed to, and calls `host.left()`; the bridge then stays silent, and
// the view is loaded again in a new frame with a new bridge.
//
// It returns `post(message)`, which posts `message` over the port while there is one.
"use strict";

globalThis.aspenBridge = function aspenBridge(frame, host) {
  let loads = 0;
  let port = null;
  frame.addEventListener("load", () => {
    if (port !== null) {
      port.close();
      port = null;
    }
    loads += 1;
    if (loads > 1) {
      host.left();
      return;
    }
    const pipe = new MessageChannel();
    const ours = pipe.port1;
    ours.onmessage = (event) => {
      if (port === ours) {
        host.send(event.data);
      }
    };
    port = ours;
    frame.contentWindow?.postMessage({ aspen: 1, type: "hello", context: host.context() }, "*", [
      pipe.port2,
    ]);
  });
  return {
    post(message) {
      port?.postMessage(message);
    },
  };
};
