# Settings search

Settings, community settings, and the Administration Dashboard each have a field that finds their
settings by name and takes the reader to the one they pick.

## Where it lives

| Part                                   | Where                                                                                  |
| -------------------------------------- | -------------------------------------------------------------------------------------- |
| The field and its list                 | `SettingSearch` (`src/features/settings-search`)                                       |
| What each surface holds                | `USER_SETTINGS`, `COMMUNITY_SETTINGS`, `ADMIN_SETTINGS` (`userSettings.ts`, and so on) |
| Matching                               | `searchSettings` (`match.ts`)                                                          |
| Going to a setting                     | `useSettingJump`, `waitForSetting` and `revealSetting` (`reveal.ts`)                   |
| The outline                            | `[data-setting-highlight]` in `styles.css`                                             |
| Dialogs a setting may live in          | `SettingDialogsProvider`, `OpensForSetting`                                            |
| Whether each anchor is there, and once | `anchors.test.ts`                                                                      |

The field sits under Settings' title, above community settings' tabs, and at the top of the
dashboard's rail.

## The indexes

Each surface has an index, a list of entries in the order the surface shows them. An entry is a
control, a section, or a tab:

- `id`, which the element it leads to carries as `data-setting`.
- `label`, the words its control shows, read from the same catalogue key.
- `hint`, the words under it.
- `place`, where it lives, outermost first: a tab, a section, or a dialog. The list shows it under
  the label.
- `tags`, other words people may look for it by: a catalogue string of its own, so each language has
  its own. No entry has tags yet.
- `tab`, the tab it is on.
- `dialog`, the dialog it is in (`security` or `email`).
- `availability`, whether the reader may use it.

Searching tabs is impossible: a tab that is not open is not drawn, so an index is written by hand
rather than gathered from the page.

### Anchors

The element an entry leads to carries `data-setting`:

- Spread with `settingAnchor(id)` on the element.
- Or passed as the `setting` prop of a control that takes one: `ChoiceCheckbox`, `StepSlider`,
  `DeviceSelect`, `VolumeSlider`, the dashboard's `Section`.

`SettingId` is the union of every index's ids, so an anchor naming an id no index has does not
compile. `anchors.test.ts` reads every component's source and fails for an entry whose id is written
anywhere but exactly once. A setting drawn one of two ways (zoom, a slider or a sentence saying what
zooms instead) names its id through one constant.

The GPUI client's indexes name their settings by these ids (`client/gpui/app/src/settings_search`).
`scripts/check_lockstep.py settings-search-ids` fails on an id of its that no index here has, so an
id renamed here is renamed there in the same commit. A setting the GPUI client alone has, because
the browser engine here provides what it controls (OpenH264 and the spell checker, on Linux), is
listed in that check's `GPUI_ONLY_SETTINGS` with its reason.

A new control on one of these surfaces gets an entry and an anchor.

## Matching

- The label, hint, place, and tags are matched against the query in the language shown.
- Each is lowercased by that language's rules, then decomposed with its marks taken off, so "é" is
  found by "e" and "İ" by Turkish "i".
- Every word of the query must be found, in any order.
- Entries found in their label alone come first, then the rest, each in the index's order.
- An empty query finds nothing.
- `spec/settings_search_vectors.json` holds the folding, the words, and the order to the GPUI
  client's (`aspen_client_core::settings_search`); `match.test.ts` runs it.

## What the reader may not use

Each surface gives its index a context, and each entry's `availability` decides from it:

- `denied`: a permission keeps it from the reader. The list marks it "(Access Denied)".
  - A tab of the dashboard the caller may not open (`useAllowedTabs`).
  - A tab of community settings their access does not open (`communityTabsFor`, which the modal's
    own tabs follow too).
  - A control in community settings that needs Manage community, ownership, or the like.
- `unavailable`: this device, deployment, or account does not offer it. The list marks it "(Not
  Available)".
  - The desktop app's choices in a browser, or push on a computer.
  - Email where the deployment sends none.
  - The password of a user of another deployment.
  - Leaving a community one owns.

Either is listed, disabled, and cannot be picked.

The contexts are read from the same conditions the controls are drawn under:

- Settings: `useUserSettingsContext`.
- Community settings: `CommunitySettingSearch`.
- The dashboard: `AdminSettingSearch`.

## Going to a setting

Picking an entry empties the field. Then `useSettingJump`:

1. Opens the entry's tab: community settings' selected tab, or the dashboard's `/admin/{tab}`.
2. Opens its dialog through the opener `OpensForSetting` registered. Sign-in and security and Email
   register theirs, each through its `UnsavedChangesGuard`'s `open`.
3. Waits a frame, so the list has closed and given focus back.
4. Waits for the anchor to be drawn (`waitForSetting`), up to `REVEAL_WAIT_MS`, since a tab or
   dialog whose content is read from the server draws it only once the read answers.
5. Scrolls it to the middle of its scroller (`revealSetting`): smoothly, or at once where motion is
   reduced or off.
6. Focuses it, or the first control inside it, so the keyboard carries on from there.
7. Outlines it in the accent colour: an outline rather than a border, so nothing around it moves.
   - The outline stays `HIGHLIGHT_HOLD_MS` (one second) at any animation speed, since it says where
     the reader was taken.
   - It then fades over `--motion-slow`, which follows the speed.
   - With animations off, it goes at once when its second is up.

A newer pick, or the surface closing, gives up on the one before and takes its outline away.
