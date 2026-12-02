// electron-builder's `afterSign` hook: the Mac app's OBS files checked again once electron-builder
// has signed what it signs (`checkMac` in `check-libobs.mjs`), so a file it signed over the OBS
// Project's signature fails the build. electron-builder runs it only when it signs.
import { checkMac } from "./check-libobs.mjs";

export default function checkSignedLibobs(context) {
  if (context.electronPlatformName === "darwin") {
    checkMac(context);
  }
}
