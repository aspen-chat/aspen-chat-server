# Installing

Only the terminal installs (`app::plugin::install::install`).

## Install steps

1. Check the manifest (`Manifest::check`):
   - a reversed-domain id;
   - semver;
   - interface version 1;
   - every message key the manifest names is present in its default language;
   - settings fields are well formed;
   - permissions and what they need go together.
2. Compile the component against the host's linker, to prove it imports nothing the host lacks
   (`Plugins::check_component`).
3. Show what it asks for.
4. Write the row of `plugin`: manifest, component, granted permissions, `mode`, `position`, and
   settings. It starts off.

`dms` is granted only with `--grant-dms`.

## The principal

A manifest with a `principal` makes its account:

- a `user` row with `bot` set, no owner, and `plugin` naming it;
- `app::bot::delete` refuses to delete it;
- its commands are published as any bot's are.

## Upgrading

An upgrade replaces the manifest and component. It keeps the mode, the order, whether it is on, and
the settings it still has. It asks again when the plugin asks for more.

A plugin receives only the settings its manifest declares now (`settings::effective`), the
deployment's and each community's alike: a stored value whose field is gone, or whose field has
changed its type, range, or options so that the value no longer fits, is not passed on, and the
field's default is in its place.

## Remove and purge

| Command  | Does                                                                                                                                                                                      | Keeps                                                                                             |
| -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| `remove` | Turns it off and drops the component at once. Saves a job (`retirePlugin`) that deletes its annotations a batch at a time and takes its principal out of every community fifty at a time. | Everything else.                                                                                  |
| `purge`  | Deletes its settings at once. Saves a job (`purgePlugin`) deleting its storage, usage counts, timers, capability URLs, and communities' rows a batch at a time.                           | The row (the record that it was installed) and its principal, which installing it again takes up. |

Both jobs are described in [Jobs](../jobs/index.md).

Annotations deleted after `remove` go without events. No read shows a removed plugin's annotations
while the job runs, and clients draw none for a plugin `GET /plugins` does not list, which the
`pluginCatalogueChanged` frame has them read again (below).

## The dashboard

Settings, mode, order, and on/off are also the dashboard's, under the deployment permission Manage
plugins (`/admin/plugins`, `/admin/plugin-order`).

## Announcing changes

1. Every change touches `updated_at`.
2. It is announced on the core NATS subject `aspen.plugins.changed` (`registry::announce`).
3. Every API server reloads on it (`Plugins::reload`), compiling a component again only when its
   SHA-256 changed.
4. Each API server then writes an `ephemeral` frame `{"serverEvent":"pluginCatalogueChanged"}` to
   every event stream it holds (`EventFeed::tell_everyone`), with no permission check: the catalogue
   is every signed-in user's. The client reads `GET /plugins` again and drops the annotations,
   cards, and community plugin settings of plugins no longer listed. A client that loads after the
   change reads the new catalogue as it starts.
5. A client that was not connected meanwhile hears of it as it connects again: `GET /plugins`
   answers the catalogue's `revision`, and every `ready` names the revision its server runs
   (`pluginCatalogue`). A client reads the catalogue again only when the two differ, so a reconnect
   costs no read unless the plugins changed. The revision is a hash of what each API server loaded
   (`Plugins::catalogue_revision`: each plugin's id, `updated_at`, component digest, mode, granted
   permissions, and principal, in order), so every server that runs the same plugins names the same
   one, and a client moving between them reads nothing again.
