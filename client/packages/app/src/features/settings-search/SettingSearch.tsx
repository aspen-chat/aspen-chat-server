import { MagnifyingGlassIcon } from "@phosphor-icons/react";
import { useMemo, useState } from "react";
import { ComboBox, Input, ListBox, ListBoxItem, Popover, type Key } from "react-aria-components";
import { inputClass } from "@/features/auth/styles";
import { useLanguageSetting, useMessages } from "@/i18n/context";
import { searchSettings, type Found } from "./match";
import type { SettingEntry } from "./settingEntries";

/**
 * A field that finds the settings of one surface (Settings, a community's settings, the
 * dashboard) by what they are called, what their hints say, where they live, and their tags, in
 * the language shown, listing what it finds beneath it. What the reader may not use is listed
 * too, marked and not to be picked. Picking one empties the field and hands the entry to
 * `onPick`, which takes the reader to it (`useSettingJump`).
 */
export function SettingSearch<Context, Tab extends string>({
  entries,
  context,
  onPick,
  className,
}: {
  entries: readonly SettingEntry<Context, Tab>[];
  context: Context;
  onPick: (entry: SettingEntry<Context, Tab>) => void;
  className?: string;
}) {
  const m = useMessages();
  const { resolved } = useLanguageSetting();
  const [query, setQuery] = useState("");
  const found = useMemo(
    () => searchSettings(entries, query, context, m, resolved.locale),
    [entries, query, context, m, resolved.locale],
  );
  const unusable = found.filter((f) => f.availability !== "available").map((f): Key => f.entry.id);
  return (
    <ComboBox
      aria-label={m.settingSearch.label}
      items={found}
      inputValue={query}
      onInputChange={setQuery}
      value={null}
      onChange={(key) => {
        const picked = found.find((f) => f.entry.id === key);
        if (picked?.availability !== "available") {
          return;
        }
        setQuery("");
        onPick(picked.entry);
      }}
      disabledKeys={unusable}
      menuTrigger="input"
      allowsEmptyCollection
      defaultFilter={() => true}
      {...(className === undefined ? {} : { className })}
    >
      <div className="relative">
        <MagnifyingGlassIcon
          size={16}
          aria-hidden="true"
          className="pointer-events-none absolute top-1/2 start-2.5 -translate-y-1/2 text-ink-faint"
        />
        <Input
          type="search"
          placeholder={m.settingSearch.placeholder}
          className={inputClass + " w-full ps-8 text-sm"}
        />
      </div>
      <Popover className="max-h-80 min-w-(--trigger-width) overflow-y-auto rounded-md border border-line bg-surface-raised p-1 shadow-lg">
        <ListBox
          className="outline-none"
          renderEmptyState={() =>
            query.trim() === "" ? null : (
              <p className="px-2 py-1 text-sm text-ink-muted">{m.settingSearch.none}</p>
            )
          }
        >
          {(item: Found<SettingEntry<Context, Tab>>) => (
            <ListBoxItem
              id={item.entry.id}
              textValue={item.label}
              className="flex cursor-default flex-col rounded px-2 py-1 text-sm outline-none focus:bg-surface-hover disabled:text-ink-muted"
            >
              <span>
                {item.label}
                {item.availability !== "available" && (
                  <span className="ms-1.5 text-xs text-ink-muted">
                    {item.availability === "denied"
                      ? m.settingSearch.accessDenied
                      : m.settingSearch.unavailable}
                  </span>
                )}
              </span>
              {item.place.length > 0 && (
                <span className="text-xs text-ink-muted">{item.place.join(" · ")}</span>
              )}
            </ListBoxItem>
          )}
        </ListBox>
      </Popover>
    </ComboBox>
  );
}
