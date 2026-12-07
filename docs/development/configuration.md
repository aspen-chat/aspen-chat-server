# Configuration for developers

Where the servers' settings are read in code, and what a development deployment sets. What each
setting does, its default, and what an operator does with it are in the operator guide's
[Configuration](../operators/configuration/index.md); why each is shaped as it is, in the
[configuration design notes](../architecture/operations/configuration-design-notes.md). The rules
for adding a setting are in `AGENTS.md`, under Configuration.

## How settings are read

- The API server's settings are `server/app/src/aspen_config.rs` (`aspen_config`), the voice
  server's `voice_server/src/config.rs`.
- The API server reads `aspen.toml` from its working directory, and environment variables with the
  `ASPEN_` prefix, which override the file (`__` separates nested keys:
  `ASPEN_VOICE__IDLE_SESSION_SECONDS`). The voice server reads `voice_server.toml` and
  `ASPEN_VOICE_SERVER_` the same way.
- Every setting can be given in the environment. A setting that is a list or a table deserializes
  with `aspen_config_values::list` or `table` (`config_values/`, shared with the voice server), which
  also read text: a list as values separated by commas or a JSON array, a table as a JSON object.
- `aspen-migrate` and the operator subcommands read the same configuration as the server.

## A development deployment

- `public_url` is the Vite dev server's, `http://localhost:5173`, which proxies the server's own
  paths to the API server (`cargo run -- --no-https --port 8000`). A deployment reached from other
  devices is served over HTTPS instead: [HTTPS in development](local-https.md).
- `[email] smtp_url = "smtp://localhost:1025"` hands mail to the `mailpit` service of
  `docker-compose.yaml`, whose inbox is at http://localhost:8025.
- `[federation.development]` (`extra_root_certificates`, `allow_private_addresses`) lets deployments
  side by side on one machine federate; `scripts/dev_federation.py` sets it
  ([Building and running](building-and-running.md#two-deployments-that-federate)).

## Where each setting is used

| Setting                                                         | In code                                                                                                                                                                                                         | Operator page                                                                         |
| --------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| `public_url`                                                    | Every link to the deployment is built on it; `GET /deployment` gives it to clients as `webClientUrl`. Its host names the passkeys and, over `https`, the federation domain, which the first server pins in the database. | [Address](../operators/configuration/address.md)                                      |
| `[web_client] dir`                                              | `api::web_client` serves it at `public_url`, answering every path the API does not own with its `index.html` and Open Graph tags ([The web client](../architecture/web-client/index.md)).                       | [Address](../operators/configuration/address.md#web_client)                           |
| `database_url`                                                  | `aspen_database` (`server/database/`), with libpq's TLS parameters over OpenSSL.                                                                                                                                | [Services](../operators/configuration/services.md)                                    |
| `database_pool_size`, `database_pool_wait_seconds`              | `aspen_database::Pool`. Every write holds a connection until its event is acknowledged; a wait past `database_pool_wait_seconds` is refused with `serverBusy`.                                                  | [Services](../operators/configuration/services.md)                                    |
| `nats_url`, `nats_auth_token`, `[nats_user]`                    | `aspen_bus`. `[nats_user]` is for a NATS with users, as it has once each voice server signs in as a user of its own allowed only its own subjects ([Voice](../architecture/voice/index.md)).                    | [Services](../operators/configuration/services.md)                                    |
| `[nats] monitor_url`                                            | Sizes the two in-memory streams to what NATS has; the dashboard shows the limit ([NATS memory](../architecture/nats-memory.md)).                                                                               | [Services](../operators/configuration/services.md#nats-memory)                        |
| `[nats.tls]`, `[valkey.tls]`, `[media.s3.tls]`, `[email.tls]`   | `aspen_tls::TlsFiles` (`tls/`): `ca_file`, and `cert_file` and `key_file` (not for S3).                                                                                                                         | [Services](../operators/configuration/services.md#tls-to-the-services)                |
| `[voice]`                                                       | The voice servers themselves are rows of `voice_server` ([Voice](../architecture/voice/index.md)).                                                                                                              | [Voice](../operators/configuration/voice.md)                                          |
| `[media.s3]`                                                    | `app::media_store`. Clients upload straight to `public_endpoint` by presigned URLs.                                                                                                                             | [Media](../operators/configuration/media.md#medias3)                                  |
| `[media.directory]`                                             | `app::media_store::Directory`, served by `api::media` at `public_base_url`, for a deployment of one API server.                                                                                                 | [Media](../operators/configuration/media.md)                                          |
| `[media] max_attachment_bytes`                                  | Upload URLs are signed for it. Files a browser could run are stored and served as `application/octet-stream` (`app::attachment::INLINE_TYPES`).                                                                | [Media](../operators/configuration/media.md#media)                                    |
| `[media.previews]`                                              | `aspen_previews` and the `aspen-svg-render` program ([Attachment previews](../architecture/attachment-previews/index.md)).                                                                                     | [Previews](../operators/configuration/previews.md)                                    |
| `[limits]`                                                      | `max_communities_per_user` bounds what an event stream connection reads and how far a profile change fans out. The event stream caps are `app::stream_admission`.                                               | [Accounts](../operators/configuration/accounts.md#limits)                             |
| `[auth]`                                                        | `android_apps` is served in `/.well-known/assetlinks.json` ([Sign-in and security](../architecture/sign-in-and-security/index.md)).                                                                            | [Accounts](../operators/configuration/accounts.md#auth)                               |
| `[identity_providers]`                                          | The providers themselves are rows of `identity_provider` ([Identity providers](../architecture/sign-in-and-security/identity-providers.md)).                                                                    | [Identity providers](../operators/configuration/identity-providers.md)                |
| `[presence] away_after_seconds`                                 | `app::user_status` ([Event routing](../architecture/event-routing/presence.md)).                                                                                                                               | [Accounts](../operators/configuration/accounts.md#presence)                           |
| `[search]`                                                      | `app::deep_search` ([Search](../architecture/search.md)).                                                                                                                                                       | [Search](../operators/configuration/search.md)                                        |
| `[rate_limits]`                                                 | Laid over `server/app/src/rate_limits.toml`, which documents the format, by `app::rate_limit`; see the rate limit rules in [The REST API](../architecture/rest-api.md#rate-limits).                            | [Rate limits](../operators/configuration/rate-limits.md)                              |
| `[metrics]`                                                     | `aspen_metrics`, on a listener of its own ([Benchmarking](../architecture/benchmarking.md)).                                                                                                                    | [Metrics](../operators/configuration/metrics.md)                                      |
| `[health] listen_addr`                                          | A private worker's health listener; a server that takes requests answers on its own ([Health](../architecture/health.md)).                                                                                     | [Metrics](../operators/configuration/metrics.md)                                      |
| `[connections]`                                                 | The listener (`server/src/connections.rs`); `request_seconds` is `api::deadline`.                                                                                                                              | [Connections](../operators/configuration/connections.md#connections)                  |
| `event_queue_size`, `event_feed_shards`, `event_retained_mib`   | `app::event_feed` ([Event routing](../architecture/event-routing/index.md)).                                                                                                                                   | [Connections](../operators/configuration/connections.md#event-delivery)               |
| `[federation]`                                                  | `app::federation` ([Federation](../architecture/federation/index.md)).                                                                                                                                          | [Federation](../operators/configuration/federation.md)                                |
| `[push] enabled`                                                | `app::push` ([Push](../architecture/push.md)).                                                                                                                                                                  | [Push](../operators/configuration/push.md)                                            |
| `[email]`                                                       | `app::email`; `max_per_second` is counted in Valkey ([Email](../architecture/email/index.md)).                                                                                                                 | [Email](../operators/configuration/email.md)                                          |
| `[jobs]`                                                        | `app::jobs`; which jobs there are is in the database ([Jobs](../architecture/jobs/index.md)).                                                                                                                  | [Jobs](../operators/configuration/jobs.md)                                            |
| `[plugins]`                                                     | `aspen_plugin_runtime` and `app::plugin`; which plugins are installed, and their settings, are in the database ([Plugins](../architecture/plugins/index.md)).                                                  | [Plugins](../operators/configuration/plugins.md)                                      |

## Deployment settings

What the deployment's administrators decide is not in `aspen.toml` but in the database, so every
server follows one answer and a change needs no restart: the deployment settings
(`app::deployment_settings`, one row of `deployment_settings`, each server keeping a copy that
follows changes through the NATS key-value bucket `aspen_settings`). They are the display name and
icon (which also name the system account and what authenticators call the deployment),
`registration_invite_required`, `require_two_factor`, `bots_enabled` and `bots_max_per_user`,
`large_community_members`, `custom_emoji_limit`, `upload_quota_gib`, `mana_max_recharge`,
`mana_max`, and `mana_attachment_cost` (how fast a busy channel fills; see
[Channel mana](../architecture/channel-mana/index.md)), `evidence_retention_days`, `file_transfers`,
`email_required`, `email_verification_required`, `newsletter_enabled`, `event_stream_mib` and
`voice_report_stream_mib` (how much of NATS's memory each in-memory stream reserves, automatic when
unset; see [NATS memory](../architecture/nats-memory.md)), and the federation gates (`emigration`
and `immigration` for users and for bots, each `closed`, `open`, `allowList`, or `blockList`, a
shared list, and whether a first arrival from elsewhere needs a registration invite). Holders of
Manage deployment settings change them in the dashboard, holders of Manage federation the gates, and
`aspen-chat-server settings show|set` any of them; see
[Administration](../architecture/administration/deployment-settings.md) and the operator guide's
[Deployment settings](../operators/configuration/deployment-settings.md).
