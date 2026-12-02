import type { Messages } from "@/i18n/messages";

/**
 * Whether the reader may use a setting the search found: `denied` where a permission they lack
 * keeps it from them, `unavailable` where this device, this deployment, or this account does not
 * offer it. Either is listed, marked, and cannot be picked.
 */
export type Availability = "available" | "denied" | "unavailable";

/** A dialog a setting lives in, which picking it opens (`useOpensForSetting`). */
export type SettingDialog = "security" | "email";

/**
 * One thing the settings search finds: a control, a section, or a tab. The control it leads to
 * carries `data-setting` set to `id` (`settingAnchor`), on its outermost element, which is what is
 * scrolled to and outlined.
 */
export interface SettingEntry<Context, Tab extends string> {
  id: string;
  /** What it is called, in the same words its control shows. */
  label: (m: Messages) => string;
  /** The words under it, searched too. */
  hint?: (m: Messages) => string;
  /** Where it lives, outermost first (a tab, a section, a dialog), shown beside it and searched. */
  place: (m: Messages) => readonly string[];
  /**
   * Other words people may look for it by, which the search reads as it reads the label: a
   * catalogue string of its own, so each language has its own.
   */
  tags?: (m: Messages) => string;
  /** The tab it is on, which picking it opens first. */
  tab?: Tab;
  /** The dialog it is in, which picking it opens before it is looked for. */
  dialog?: SettingDialog;
  /** Whether the reader may use it, `available` when left out. */
  availability?: (context: Context) => Availability;
}

/**
 * Keeps an index's ids as their literal strings, so `SettingId` names each and an anchor naming
 * one that no index has does not compile.
 */
export function settingIndex<Context, Tab extends string = never>() {
  return <const Entries extends readonly SettingEntry<Context, Tab>[]>(entries: Entries) => entries;
}

/** `denied` unless `allowed`. */
export function allowedIf(allowed: boolean): Availability {
  return allowed ? "available" : "denied";
}

/** `unavailable` unless `offered`. */
export function offeredIf(offered: boolean): Availability {
  return offered ? "available" : "unavailable";
}
