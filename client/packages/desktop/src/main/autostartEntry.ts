/**
 * The XDG autostart entry that opens the app in the background when the user signs in to a
 * Linux desktop (`~/.config/autostart/aspen.desktop`), for the packages whose app is a file the
 * entry can name: the deb's executable, or the AppImage itself. A Flatpak's is the Background
 * portal's to write, which this does not do.
 */

/** The argument a launch at sign-in carries, which keeps the window hidden (`background.ts`). */
export const BACKGROUND_ARG = "--background";

/**
 * One argument of an `Exec` key, quoted as the Desktop Entry Specification asks: inside double
 * quotes, with `"`, `` ` ``, `$`, and `\` escaped by a backslash. `%` starts a field code
 * anywhere in the key, so it is doubled.
 */
export function execArgument(argument: string): string {
  return `"${argument.replace(/["`$\\]/g, (character) => `\\${character}`).replace(/%/g, "%%")}"`;
}

/**
 * The entry for `executable`, named `name` in the session's list of what starts with it and
 * shown with the icon named `icon`, the deb's. The escapes of a string value (`\s`, `\n`, `\t`,
 * `\r`, `\\`) apply to `Exec` after its own quoting, so each backslash the quoting wrote is
 * doubled again.
 */
export function autostartEntry(executable: string, name: string, icon = "aspen"): string {
  const exec = `${execArgument(executable)} ${BACKGROUND_ARG}`.replace(/\\/g, "\\\\");
  const label = name.replace(/[\r\n]/g, " ");
  return [
    "[Desktop Entry]",
    "Type=Application",
    `Name=${label}`,
    `Exec=${exec}`,
    `Icon=${icon}`,
    "Terminal=false",
    "X-GNOME-Autostart-enabled=true",
    "",
  ].join("\n");
}
