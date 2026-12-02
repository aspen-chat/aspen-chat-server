import type { ADMIN_SETTINGS } from "./adminSettings";
import type { COMMUNITY_SETTINGS } from "./communitySettings";
import type { USER_SETTINGS } from "./userSettings";

/** The id of something the settings search finds, in one of the three indexes. */
export type SettingId =
  | (typeof USER_SETTINGS)[number]["id"]
  | (typeof COMMUNITY_SETTINGS)[number]["id"]
  | (typeof ADMIN_SETTINGS)[number]["id"];

/**
 * Marks the element the setting `id` is: spread on its outermost element, or passed as the
 * `setting` prop of a control that takes one, which spreads it the same way (nothing, without
 * one). `anchors.test.ts` holds every index entry to one.
 */
export function settingAnchor(id: SettingId | undefined): { "data-setting"?: SettingId } {
  return id === undefined ? {} : { "data-setting": id };
}
