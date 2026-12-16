# Roles, permissions, and pins

## Where it lives

| Part              | Where                                                                                                          |
| ----------------- | -------------------------------------------------------------------------------------------------------------- |
| The resolver      | `packages/protocol/src/permissions.ts` (mirrors the server's `app::permissions`)                               |
| Shared test cases | `spec/permission_vectors.json` at the repository root                                                          |
| Management UI     | `src/features/community-settings`                                                                              |
| Name colours      | `src/features/users/nameColor.ts`, `src/theme/nameColors.ts`, `nameHueOf` (`packages/protocol/src/nameHue.ts`) |

## Resolving permissions

Roles and permissions resolve on the client with `packages/protocol/src/permissions.ts`, by the same
rules as the server's `app::permissions`.

**Both resolvers run the cases in `spec/permission_vectors.json`. A change to either resolver must
change the vectors and the other resolver with it.**

## Store state

The store holds:

- each community's roles;
- channel and category overrides;
- every known member's roles.

They come from the `roles` sideload, which the bootstrap and `loadCommunity` ask for, and from
`role`, `channelOverride`, `categoryOverride`, and `userCommunity` events.

| Question                               | Store method               | Topic                | Hooks                               |
| -------------------------------------- | -------------------------- | -------------------- | ----------------------------------- |
| What may the caller do in a community? | `access(communityId)`      | `access:<id>`        | `useAccess`, `useCan`               |
| What may the caller do in a channel?   | `channelAccess(channelId)` | `channelAccess:<id>` | `useChannelAccess`, `useChannelCan` |

- A thread's channel permissions are its parent's.
- In a DM the caller has every channel permission, and pinning.
- `UserCommunity.sortIndex` is `null` on everyone's membership but the caller's.

## Hidden controls

Controls the caller may not use are not shown:

- adding and arranging channels;
- the invite manager's create and revoke;
- the composer's attach, poll, and send. A note replaces the box without sending;
- message delete, pin, reaction, and thread actions;
- voice moderation, joining, and sharing;
- renaming and deleting a channel from its menu;
- removing an attachment or someone's reaction.

**Why:** the server refuses anyway. Hiding only keeps the UI honest.

## Losing and gaining access

| Change                                                                                                                                           | What the client does                                                                                                                                                                                                                                                                                                                   |
| ------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The caller loses sight of a channel                                                                                                              | The store lets it go at once, as on `channelRemoved`                                                                                                                                                                                                                                                                                   |
| An event the server says widens the caller's access (`widensAccess`, which `EventStream` hands on as `onAccessWidened`, for a repeated copy too) | After a random pause of at most `ACCESS_RELOAD_SPREAD_MS`, which also lets the change commit, `AspenSync` forgets every refusal held (`RecordStore.forgetRefusals`), so what is on screen asks again, and reads the community again unless a read of it was sent since; the server sends nothing about channels a member could not see |
| A category's own overrides no longer leave the caller View channel                                                                               | The store lets go of the category and its overrides. Its channels the caller may still view stay filed under it, and the sidebar shows them at the top level                                                                                                                                                                           |
| The caller loses Manage invites                                                                                                                  | The store lets go of every invite but the caller's own. Without it the server sends only the caller's own                                                                                                                                                                                                                              |

- Categories follow the same rule as channels, by their own overrides alone.
- While a read is being installed (a bootstrap, a community's read), nothing is let go until all of
  it is in (`RecordStore.#settlingAccess`): a read brings roles, overrides, the caller's own roles,
  and at a bootstrap their deployment permissions one after another, and what the caller may view is
  judged once by all of them together, never by one read's roles and an earlier read's memberships.
- A category the store does not hold counts in `channelAccess` as denying View channel. A channel's
  own overrides may grant it again.

## Voice

A join offer says whether the caller may speak and share (`VoiceCallState.canSpeak`, `canShare`).
Without Speak the call joins to listen, opening no microphone.

## Community settings

`src/features/community-settings` is the management UI.

### `CommunitySettingsDialog`

Opened from the wrench in the sidebar's header, by pressing or right-clicking the community's name
above its channels, and from its menu on the rail (`CommunitySettingsModal`, the same modal without
the wrench). A search above the tabs finds its settings and opens the tab each is on (see
[settings-search.md](settings-search.md)). Which tabs the caller's access opens is
`communityTabsFor`.

| Section  | Holds                                                                                                                                                                                                                                                                                                   |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Overview | Name and icon, for holders of Manage community New members (the default channel, among the text channels they can see, and "Don't post a message when someone joins", each saved as it changes; see the server's `docs/architecture/joining.md`), the caller's own nickname, ownership, delete or leave |
| Layout   | For holders of Manage channels or Manage categories: `LayoutPanel`, the channels and categories as one list to arrange, rename, and delete, and New category (see [rail-and-channel-list.md](rail-and-channel-list.md))                                                                                 |
| Roles    | Templates, and a grouped `PermissionChecklist` whose unheld permissions are disabled, in up to four columns as its width allows; the modal widens to Settings' width on this tab                                                                                                                        |
| Members  | Each member by their nickname, with their roles, Remove, Clear nickname (Manage nicknames; see [profiles-and-icons.md](profiles-and-icons.md)), and Ban for holders of Ban members, over those ranked below them (`useMemberModeration`, which a person's menu shares)                                  |

### Bans

`BanDialog` takes:

- a reason;
- how long for;
- for a banner who also holds Manage messages, whether the member's messages from the last hour or
  day go too.

`BannedList`, beneath the members, shows the standing bans with Lift ban.

- Bans are `RecordStore.bans`, topic `bans:<communityId>`.
- `useBans` reads a page on first use. `ShowMore` reads the next while `RecordStore.listComplete`
  says there is one: the store keeps the `nextCursor` each answer gave (`listCursor`), which asks
  for the page after, and the list is whole once that is `null`, however many a page held. Server
  mutes and invites are held and paged the same way.
- `communityBan` events keep them, and reach holders of Ban members.

Someone banned who tries an invite is answered `banned` with the reason, which the invite screen
shows.

### Bulk bans

Above `BannedList`, holders of Ban members open `BulkBanDialog` (Ban by join time), which the
dashboard's users directory shares for Ban users (see [administration.md](administration.md)). Its
steps:

1. **The window:** the last 15 minutes, hour, 6 hours, day, or 7 days, each ending at the server's
   now (`AspenSync.clock`), or two times typed on the reader's own clock, the end optional.
2. **The preview:** `AspenSync.loadBulkBanCandidates` reads pages, storing the sideloaded accounts,
   until the last or until it holds `maxAccounts` rows, passed-over rows included, and then says to
   narrow the window. Each row has a tickbox, ticked for everyone a ban reaches; a passed-over row's
   is disabled and says why (`skip`). `BanFields` take the reason, length, and, where the banner may
   delete messages (Manage messages, or Remove content on the dashboard), the deletion window.
3. **The progress:** `AspenSync.bulkBan` stores the bulk ban the `202` answers, and `useBulkBan`
   follows it by topic `bulkBan:<id>` as `bulkBanChanged` events move it on (no polling): how many
   of the total are banned and passed over, the messages deleted, and how it ended. Closing leaves
   the job running.

`RecordStore.putBulkBan` keeps whichever record is further along (`furtherAlong`), so a stale `202`
or a replayed event never moves one back, and holds the latest 20 by id. `AspenSync.loadBulkBan`
reads one by id. See the server's
[bulk bans](../../../docs/architecture/roles-and-permissions/bulk-bans.md).

### `AccessDialog`

Opened from a channel's menu or a category's lock.

- It leads with three presets: everyone, only some roles, read-only.
- A preset shows as the current one only when the overrides are exactly that preset's
  (`currentPreset`, comparing each override's allows and denies as sets and leaving out empty ones).
  Anything else shows as Custom, and Apply stays disabled until a preset is chosen on purpose, since
  applying one clears every override it does not hold.
- The selection follows the overrides when they change under it (an edit under Advanced, or someone
  else's) for as long as the reader has not moved it (`selects`); once they have, it is theirs to
  apply or abandon.
- Advanced holds per-role allow, default, and deny.
- Check access holds a per-member explanation (`explain`). Where the overrides deny View channel to
  a holder of View all channels, it names the roles that give that instead.
- A preset lets its roles in before shutting everyone else out, so their members never lose the
  channel in between.

## Choosing a member

Wherever a member is chosen (the Members tab, handing over ownership, Check access),
`useMemberSearch`:

1. shows the member sample until something is typed;
2. then, for those the server lets search every member, searches with `AspenSync.searchMembers`.

- The server's search matches nicknames too.
- The rule for who may search is mirrored on the client, so the field is not offered to anyone
  refused.
- `AspenSync.searchMembers` caches the people found and their roles without adding them to the
  sample.
- A search answers `{data, nextCursor}`, a page of `MEMBER_SEARCH_PAGE`; `searchMembers` takes that
  cursor for the page after. `useMemberSearch` shows the first page only: typing more narrows it.
- `MemberPicker` is the combobox the dialogs and the search dialog's From share. Emptying it chooses
  no one; where it narrows something (From), it also offers an Anyone option that does
  (`useAnyoneOption`, which the dashboard's `AdminUserPicker` uses too).

## Pins

Pins are store state per channel: topic `pins:<channelId>`, `usePins`. They are read once on first
use and kept by `pin` events. A `pin` event names only its message, so a pin of a message the store
does not hold (an old one, outside every window) cannot be placed in a channel: every list held is
dropped then, and `usePins` reads again the ones being shown.

`PinsButton` shows them in the channel and DM headers:

- each pin with its author's picture;
- drawn by `MessageBody`, the same body the channel draws (text, tags, pictures, files, poll, link
  cards);
- with Unpin for those who may pin.

## Name colours

Names are drawn in their roles' colours (`src/features/users/nameColor.ts`).

### Drawing a hue

A role carries only a hue around HSV's wheel. `src/theme/nameColors.ts`:

1. draws it in OKLCH at the hue of HSV's fully saturated colour, from one lightness for light
   grounds and one for dark;
2. lowers the chroma where sRGB cannot show it;
3. darkens or lightens until it reaches 4.6:1 against the hardest ground a name sits on;
4. gives both as one `light-dark()` colour.

Its test checks every hue against every palette's surfaces and `accent-soft` in `styles.css`.

### Choosing the hue

`nameHueOf` (`packages/protocol/src/nameHue.ts`) chooses, in order:

1. the user's `nameHue`, or a deployment role's, anywhere;
2. otherwise, inside a community, its highest held role that has one.

`useNameColor(userId, communityId)` applies it. It applies nothing at all while the device
preference `NAME_COLORS` (Settings, Appearance) is off.

### What is coloured

- message authors and their tags;
- the member list. An offline row keeps the plain ink, since the row is dimmed;
- the profile card;
- call participants;
- reactors;
- pins;
- search results;
- embeds;
- `PersonName` given a `community`.

A role tag takes its role's colour. `RoleSwatch` puts a dot of it beside a role's name.

Message reads ask for `memberships`, the authors' roles where the messages were posted. `AspenSync`
notes them without adding anyone to the member sample, so an author outside it is coloured too.

### Editing a colour

The role editors offer `HuePicker`:

- whether the role has a colour;
- a hue slider (React Aria's `ColorSlider`);
- the name previewed on a light ground and a dark one, each a box whose `color-scheme` makes the
  palette's tokens resolve as in that scheme.

## Roles shown apart

A community role may be shown apart (`hoist`). The member list puts online holders under their
highest such role, highest first, above Online and Offline, each sorted by name in the reader's
language (`memberGroups`, which `spec/member_group_vectors.json` holds to the GPUI client's).

The server puts connected holders first in the member sample. So `AspenSync` reads the sample again
(`loadMemberSample`, after a random pause of at most `MEMBER_RESAMPLE_SPREAD_MS`) when:

- a role comes to be shown apart, or stops being;
- a role shown apart moves or is deleted;
- a role shown apart is given or taken.
