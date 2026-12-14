# View all channels

`viewAllChannels` is a community permission (bit 17). A member whose roles give it views every
channel and category of the community, whatever their overrides say: no override can deny it, since
overrides cannot name community permissions. Every other channel permission is decided by the
overrides as usual, so a holder posts, reacts, or joins a call in a channel only where the overrides
leave them that permission.

Code: `aspen_wire::permissions::in_channel`, through which `CommunityAccess::in_channel`
(`app::permissions`) and the GPUI client resolve, and the TypeScript client's twin
`CommunityPermissions.inChannel` (`client/packages/protocol/src/permissions.ts`), which add View
channel after both layers of overrides, as they do for a deployment moderator. The shared cases are
in `spec/permission_vectors.json`.

A holder is a viewer like any other: the channels' messages, unreads, mentions, search, the activity
feed, the email digest, and pushes for tags (`@everyone` and their roles among them) reach them, all
through the same resolver (`CommunityModel`, `Visibility`, `visibility::viewers`). With Manage
channels or Manage categories they manage hidden channels and categories too, since managing takes
only viewing (see
[Overrides and categories](overrides-and-categories.md#managing-channels-and-categories)).

## Who holds it

- New communities' Admin role, which holds every permission (see
  [Templates](roles-and-ranking.md#templates)). The Moderator template does not.
- In communities made before it existed, every role but everyone's that held every permission then
  (`m20261209_021933_view_all_channels_permission`). Everyone's role is left out even then, since it
  would show every private channel to every member.
- Any role given it by a member with Manage roles who holds it themselves.

## When access is given or taken away

1. **Who can observe what it reveals, and by which routes?** Every route a viewer has: REST reads
   alone and sideloaded, the community's event subject (each channel's events routed by
   `Aspen-Channel`, each category's by `Aspen-Category`), push, calls, search, message links, and
   the client's cache.
2. **What decides it, and where?** The roles a member holds and those roles' permissions, read by
   `in_channel` wherever a channel's visibility is decided: `channel_access`, `in_category`, the
   event feed's `CommunityModel`, and `Visibility`.
3. **When it is lost** (the role's permissions edited, the role taken or deleted, removal, a ban,
   leaving, a sign-out): the `role`, `userCommunity`, or membership event reaches the holder first.
   After it the event feed's model holds the change and the stream sends nothing more of the
   channels it hid. The call rechecks remove them from a hidden channel's call (`accessLost`), and
   pushes stop. The client's store lets the channels and categories go once `channelAccess` no
   longer gives View channel. An override cannot take it away; it can only take away what else the
   holder may do there.
4. **When it is gained**, the `role` or `userCommunity` event reaches the holder, and `AspenSync`
   reads the community again on it (its frame's `widensAccess`), which brings the channels and
   categories it lacked.
5. **Does every path announce it?** Each change to a role's permissions or to who holds a role is
   already an event. The migration's backfill is announced by nothing, as every migration's change
   is: a client open across the upgrade learns of what it reveals at its next read of the community.
6. **Inside the transaction?** As for every role change; a rollback is answered by
   `communityResync`.

`scripts/check_permissions.py`'s `view_all_channels` scenario checks it given by editing a role, and
lost by editing the role and by taking it, across REST reads, the open stream, and a call.
