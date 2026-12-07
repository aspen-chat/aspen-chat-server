# Command line

The API server's (`aspen-chat-server`) flags and operator subcommands. The operator guide says how
an operator uses them ([Installing the API server](../operators/installing/4-api-server.md)).

## Flags

| Flag                      | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--gen-openapi-schema`    | Generate the schema files and exit; it reads no configuration ([Building and running](building-and-running.md#4-the-schemas)).                                                                                                                                                                                                                                                                                                                 |
| `--no-https`              | Serve plain HTTP, behind a proxy that terminates TLS or for the Vite dev server.                                                                                                                                                                                                                                                                                                                                                               |
| `-k, --key`, `-c, --cert` | TLS key and certificate paths (PEM); without them, and without `--no-https`, the server refuses to start.                                                                                                                                                                                                                                                                                                                                      |
| `--listen-addr`           | Bind address, repeatable; each one given must bind. Given none, `0.0.0.0` and `::`, each family only where the machine has it (`aspen_sockets`).                                                                                                                                                                                                                                                                                               |
| `--port`                  | Port (default `443`).                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `--private-worker`        | Serve no requests: open no listening socket but the health checks' (`[health] listen_addr`, loopback by default), need no web client, read no events for connections, and do only the background work every API server shares (mail and digests, voice reports, standing checks, plugins' observers and timers, push; `app::context::Role`). Refuses the listening and TLS flags. Without it a server refuses to start without the web client. |

## Operator subcommands

Operator subcommands (`server/src/operator/`, run by `run_command`) read the same configuration as
the server, log to stderr, and exit.

| Subcommands                                                                                                                     | Described in                                                                     |
| ------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| `limits suspend\|resume\|status`, `bench seed\|purge`                                                                           | [Benchmarking](../architecture/benchmarking.md)                                  |
| `admin grant\|revoke\|list\|allow\|deny`, `invites create\|list\|revoke`, `settings show\|set`, `documents show\|set\|withdraw` | [Administration](../architecture/administration/index.md)                        |
| `communities unowned\|set-owner`                                                                                                | [Roles and permissions](../architecture/roles-and-permissions/index.md)          |
| `jobs list\|retry\|cancel`                                                                                                      | [Jobs](../architecture/jobs/index.md)                                            |
| `attachments purge --message\|--attachment`                                                                                     | [Reports](../architecture/reports/index.md)                                      |
| `storage import`                                                                                                                | [Ultra Lite](../architecture/ul/index.md)                                        |
| `voice-servers list\|add\|set\|remove`                                                                                          | [Voice](../architecture/voice/index.md)                                          |
| `identity-providers list\|add\|set\|remove`                                                                                     | [Identity providers](../architecture/sign-in-and-security/identity-providers.md) |
| `federation status\|list\|add\|remove\|contact\|accept-key\|list-add\|list-remove\|rotate-key --planned\|--compromised`         | [Federation](../architecture/federation/index.md)                                |
| `plugins install\|list\|show\|settings\|mode\|order\|enable\|disable\|remove\|purge`                                            | [Plugins](../architecture/plugins/index.md)                                      |

The voice server's own flags and subcommands (`--gen-signal-schema`, `estimate-capacity`) are in
[Voice](../architecture/voice/index.md) and the operator guide's
[Voice server](../operators/configuration/voice-server.md).
