# Services

Where the API server finds PostgreSQL, NATS, and Valkey.

## The services

| Setting                        | Default             |                                                                                                                                                                                                                            |
| ------------------------------ | ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `database_url`                 | required            | PostgreSQL. See [`database_url`](#database_url).                                                                                                                                                                           |
| `database_pool_size`           | two per logical CPU | The most PostgreSQL connections this server holds at once. See [Sizing the pool](#sizing-the-pool).                                                                                                                        |
| `database_pool_wait_seconds`   | `10`                | How long a request or background task waits for a pool connection before it is refused with `serverBusy`.                                                                                                                  |
| `nats_url`                     | required            | NATS with JetStream, as `host:4222`, or `tls://host:4222` over TLS; a cluster's servers as a list. See [A NATS cluster](#a-nats-cluster). The server warns at startup when NATS on another machine is reached without TLS. |
| `nats_auth_token`              |                     | The token NATS was started with, when NATS takes one token from everyone.                                                                                                                                                  |
| `[nats_user] user`, `password` |                     | The API servers' NATS user, when NATS has users. Give exactly one of this and `nats_auth_token`.                                                                                                                           |
| `[nats.tls]`                   |                     | TLS settings for NATS. See [TLS to the services](#tls-to-the-services). Given, TLS is required whatever `nats_url` names.                                                                                                  |
| `[nats] monitor_url`           |                     | The NATS server's monitoring port, as `http://host:8222`. See [NATS memory](#nats-memory).                                                                                                                                 |
| `[nats] replicas`              | `1`                 | How many of a NATS cluster's servers keep each stream, at most 5. See [A NATS cluster](#a-nats-cluster).                                                                                                                   |
| `valkey_url`                   | required            | Valkey, as `redis://host:6379`, or `rediss://host:6380` over TLS. The server refuses to start with a password in a `redis://` address unless the host is this machine.                                                     |
| `[valkey.tls]`                 |                     | TLS settings for Valkey. See [TLS to the services](#tls-to-the-services). Needs a `rediss://` `valkey_url`.                                                                                                                |

### `database_url`

Give it either way:

- `postgres://user:password@host/database`
- libpq's `host=… user=…` pairs

It takes libpq's TLS parameters:

| Parameter           |                                                                                                                                                                |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `sslmode`           | `disable`; `prefer` (the default) and `require`, which encrypt without checking the certificate unless `sslrootcert` names a file; `verify-ca`; `verify-full`. |
| `sslrootcert`       | A PEM file of the authorities to trust, or `system`.                                                                                                           |
| `sslcert`, `sslkey` | A client certificate and its key.                                                                                                                              |

Each attempt to open a connection gives up after 10 seconds unless `connect_timeout` says otherwise;
`connect_timeout=0` waits as long as the operating system does, about two minutes on Linux when
PostgreSQL does not answer.

`aspen-migrate` and the operator commands read it the same way, but `aspen-migrate` refuses a
connection through a pooler such as PgBouncer: give it PostgreSQL's own address with
`--database-url` (see [Step 3](../installing/3-configuring.md#create-the-tables)). See
[Network exposure](../installing/network-exposure.md#postgresql) for how to set PostgreSQL up for
TLS.

### When Valkey is away

- A command Valkey does not answer within a second counts as failed. Requests then go on without
  their rate limits being counted, each up to a second slower, except on the sign-in, password
  reset, registration, and invite endpoints, which answer
  [`serverBusy`](../troubleshooting/load.md#serverbusy).
- The server keeps trying to reach Valkey, from every tenth of a second to every five seconds, and
  carries on when it is back. No server needs restarting.
- A server that cannot reach Valkey when it starts stops with an error.

### NATS memory

NATS keeps Aspen's two streams in memory, and reserves each stream's whole size when it is made.
What it may reserve is `max_memory_store` in the NATS server's configuration, three quarters of the
machine's memory when left out:

```
jetstream {
  max_memory_store: 4GB
}
```

- With `monitor_url`, Aspen reads that limit from NATS's monitoring port, sizes the streams to fill
  it, and shows it in the dashboard. Turn the port on with `http_port: 8222` in the NATS
  configuration (or `-m 8222`).
- Without it, Aspen cannot read the limit (unless your NATS gives Aspen's account one), and gives
  the streams 1 GiB and 128 MiB. A NATS with less than that refuses them, and the server does not
  start: see
  [Troubleshooting](../troubleshooting/server.md#nats-does-not-have-the-memory-for-the-streams).
- The monitoring port has no password. Keep it on the deployment's own network, like NATS itself.
- An `https` `monitor_url` is read with `[nats.tls]`'s `ca_file` and client certificate.
- NATS does not take a new `max_memory_store` on a reload. Restart NATS to change it; the streams
  are made again to fit within fifteen seconds, and connected apps reload.
- In a NATS cluster, name the monitoring port of one server; the limit read is that server's.

The sizes themselves are [deployment settings](deployment-settings.md#nats-memory).

### A NATS cluster

A JetStream cluster keeps Aspen's streams through the loss or replacement of a server. Name every
server in `nats_url`, in both servers' files, and give the streams a replica on each:

```toml
nats_url = ["nats://nats-1.internal:4222", "nats://nats-2.internal:4222", "nats://nats-3.internal:4222"]

[nats]
replicas = 3
```

- A server connects to whichever it reaches first and learns the rest of the cluster from it.
- With `replicas` at the cluster's size, every server keeps every stream, in memory. A server that
  comes back empty copies the streams from the others, and the cluster goes on while more than half
  its servers are up. Each server reserves each stream's whole size from its own `max_memory_store`.
- Losing a server costs a moment, not events. Each API server reads events through a consumer on one
  server; when that server goes, it notices within two seconds and reads on from another, with a
  warning ("event feed consumer failed, reopening"). A stream whose leader was on that server takes
  nothing until the others elect a new one, usually within a few seconds: a request that writes
  meanwhile is refused with [`serverBusy`](../troubleshooting/load.md#serverbusy), having saved
  nothing, and can be sent again. A voice server's reports refused meanwhile are repaired by a
  snapshot once the stream takes its reports again.
- Replace servers one at a time, each once the server before it is current again: its `/healthz` on
  the monitoring port answers `200`. Replacing a second before the first has caught up loses the
  streams' last minute of events, and connected apps reload.
- A change to `replicas` reaches the two streams when the API servers next start. The buckets Aspen
  keeps in NATS are only ever raised to it, never lowered.

### TLS to the services

`[nats.tls]` and `[valkey.tls]` take the same keys:

| Key                     |                                                             |
| ----------------------- | ----------------------------------------------------------- |
| `ca_file`               | PEM authorities to trust besides the system's.              |
| `cert_file`, `key_file` | A PEM client certificate and its key. Give both or neither. |

### Sizing the pool

- Every write holds a connection until NATS acknowledges its event.
- So a busy server may run out of connections before PostgreSQL runs out of CPU.
- The database connections metric shows requests waiting.
- Keep the total over every API server below PostgreSQL's `max_connections`.
- When the pool runs dry (NATS is slow to acknowledge, or the server has more work than
  connections), work waits `database_pool_wait_seconds` and is then refused with `serverBusy`.

### NATS users

NATS has users once each voice server has one of its own. Then set `[nats_user] user` and `password`
for the API servers. See [Voice servers](../installing/6-voice-servers.md#give-it-a-nats-user).

## Development credentials are refused

`docker-compose.yaml` and the development scripts publish passwords and keys in Aspen's repository:
`aspen_test`, the storage keys, and `[media.s3]`'s defaults.

A server whose `public_url` is at a host other than `localhost`, a name under it, or a loopback
address refuses to start with any of them as:

- `database_url`'s password
- `nats_auth_token`
- `[nats_user] password`
- `[media.s3] access_key` or `secret_key`

It says which to change.
