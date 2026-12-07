# The crates beneath `app`

What each crate beneath `app` holds. Why they are apart from it, when code moves into one, and where
a trait impl naming one of their types goes are under Layers in `AGENTS.md`;
[the crate diagram](../diagrams/crates.md) draws them and their dependencies.

- `aspen_wire` (`server/wire/`): what the server and its clients exchange, the IDs, and the SQL
  trait macros (`wire_name_traits!` and the rest).
- `aspen_locale` (`server/locale/`): the catalogue, `t!`, and each request's language
  (`app::locale`).
- `aspen_previews` (`server/previews/`): decoding, resizing, and encoding attachments' previews,
  running the SVG renderer, and videos' posters. It names `aspen_svg_render` (`server/svg_render/`)
  without its `render` feature, for the protocol alone; with it, that crate is the program
  `aspen-svg-render`, which needs nothing of the workspace.
- `aspen_search_text` (`server/search_text/`, `app::search::search_text`): what a message is
  searched by, its content with a space between every two words written without one, which
  `aspen-migrate` uses too.
- `aspen_plugin_runtime` (`server/plugin_runtime/`): the bindings `spec/plugin.wit` generates, the
  engine and its epoch, and a call's limits.
- `aspen_database` (`server/database/`, `app::database`): connecting to PostgreSQL as `database_url`
  says, with libpq's TLS parameters over OpenSSL (`postgres-openssl`), for the pool, the operator
  commands, `aspen-migrate`, and tests. Its `Pool` times every wait for a connection and every
  statement run on one (`latency`), which the dashboard charts
  ([Administration](../architecture/administration/index.md)).
- `aspen_sockets` (`sockets/`, shared with the voice server): listening sockets of one address
  family each, so a server listens over IPv4 and IPv6 on one port, and which default addresses a
  machine without a family leaves out.
- `aspen_tls` (`tls/`, shared with the voice server): each service's TLS files, NATS connections
  made with them, and the warning for NATS reached without TLS.
- `aspen_bus` (`bus/`): the message bus behind Aspen's own types (subjects, streams and their
  consumers, key-value buckets), which `GlobalServerContext::bus` and `app::events::Publishing` hand
  out, shared with the voice server, `aspen_limits`, and `aspen-bench`; NATS JetStream is
  `aspen_bus::Bus::Nats`, and of their code only what connects names `async_nats`; `Bus::Memory`
  holds the same in the process, for a deployment of one API server.
- `aspen_ephemeral` (`server/ephemeral/`): the short-lived state every API server shares behind
  Aspen's own types (keys that expire, counters, sets, pipelines, and each Lua script as a method of
  its own: rate limit buckets, channel mana, attention, attempt counts, badges), which
  `GlobalServerContext::ephemeral` hands out; Valkey is `aspen_ephemeral::Ephemeral::Valkey`, and of
  `app` only `context`, which builds the client, names `fred`; `Ephemeral::Memory` holds the same in
  the process, bounded in bytes, for a deployment of one API server.
- `aspen_outbound` (`server/outbound/`, `app::outbound`) and `aspen_link_preview`
  (`server/link_preview/`): requests to other hosts, and fetching and reading pages for link
  previews.
- `aspen_webpush` (`server/webpush/`, `app::push::webpush`), `aspen_federation_core`
  (`server/federation_core/`, `app::federation::jws` and `policy`), and `aspen_email_templates`
  (`server/email_templates/`).

