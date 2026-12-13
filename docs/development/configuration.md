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
  with `aspen_config_values::list` or `table` (`config_values/`, shared with the voice server),
  which also read text: a list as values separated by commas or a JSON array, a table as a JSON
  object.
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

Each section of `aspen.toml` is the field of `AspenConfig` (`aspen_config.rs`) of the same name,
whose type is the section's struct, its defaults written on its fields (`[media.previews]` is
`AspenConfig::media.previews`, a `PreviewConfig`). What reads a setting is found by that field; what
the setting does, and the architecture page of the feature it serves, are on its page of the
operator guide, which the section table of its [Configuration](../operators/configuration/index.md)
names. The voice server's `VoiceServerConfig` (`voice_server/src/config.rs`) is read the same way.

## Deployment settings

What the deployment's administrators decide is not in `aspen.toml` but in the database, so every
server follows one answer and a change needs no restart: the deployment settings
(`app::deployment_settings`, one row of `deployment_settings`, each server keeping a copy that
follows changes through the NATS key-value bucket `aspen_settings`). Holders of Manage deployment
settings change them in the dashboard, holders of Manage federation the federation gates, and
`aspen-chat-server settings show|set` any of them. The operator guide's
[Deployment settings](../operators/configuration/deployment-settings.md) lists each, and
[Administration](../architecture/administration/deployment-settings.md) says how they are kept.
