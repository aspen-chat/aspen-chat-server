import type { Messages } from "@/i18n/messages";
import type { Availability, SettingEntry } from "./settingEntries";

/**
 * `text` as the search compares it: compatibility-decomposed with its combining marks taken off,
 * so "é" is found by "e" and "ｆｕｌｌ" by "full", after lowercasing by the rules of `locale`
 * (first, since Turkish lowercases "İ" whole, which its taken-apart form would not be).
 */
export function foldForSearch(text: string, locale: string): string {
  return text.toLocaleLowerCase(locale).normalize("NFKD").replace(/\p{M}/gu, "");
}

/** The words of a query, folded, which must each be found for an entry to match. */
export function queryWords(query: string, locale: string): string[] {
  return foldForSearch(query, locale)
    .split(/\s+/u)
    .filter((word) => word !== "");
}

/** An entry the search found, with what is shown of it. */
export interface Found<Entry> {
  entry: Entry;
  label: string;
  place: readonly string[];
  availability: Availability;
}

/**
 * The entries every word of `query` is found in, among their labels, hints, places, and tags:
 * those found in the label alone first, then the rest, each in the index's order. An empty
 * query finds nothing.
 */
export function searchSettings<Context, Tab extends string>(
  entries: readonly SettingEntry<Context, Tab>[],
  query: string,
  context: Context,
  m: Messages,
  locale: string,
): Found<SettingEntry<Context, Tab>>[] {
  const words = queryWords(query, locale);
  if (words.length === 0) {
    return [];
  }
  const inLabel: Found<SettingEntry<Context, Tab>>[] = [];
  const elsewhere: Found<SettingEntry<Context, Tab>>[] = [];
  for (const entry of entries) {
    const label = entry.label(m);
    const place = entry.place(m);
    const foldedLabel = foldForSearch(label, locale);
    const all = foldForSearch(
      [label, entry.hint?.(m) ?? "", ...place, entry.tags?.(m) ?? ""].join("\n"),
      locale,
    );
    if (!words.every((word) => all.includes(word))) {
      continue;
    }
    const found = {
      entry,
      label,
      place,
      availability: entry.availability?.(context) ?? "available",
    };
    (words.every((word) => foldedLabel.includes(word)) ? inLabel : elsewhere).push(found);
  }
  return [...inLabel, ...elsewhere];
}
