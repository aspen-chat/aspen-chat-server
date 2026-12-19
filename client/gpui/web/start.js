// Defines `aspenBridge`, the app's side of a plugin view's bridge, which the app calls.
import "./bridge.js";
import { fail, on_failure } from "./failure.js";

try {
  // Not a static import, so a module that cannot be fetched is said so rather than left blank.
  const app = await import("./aspen_web.js");
  on_failure(() => app.hang_up());
  await app.default();
} catch (error) {
  console.error("the app could not be loaded", error);
  fail("notLoaded");
}
