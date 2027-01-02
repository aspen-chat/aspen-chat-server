# Tech stack

What the servers are built with, and where each piece is used. The client's packages and what each
is built on are in the [client README](../../client/README.md), and the libraries its code uses in
[`client/AGENTS.md`](../../client/AGENTS.md).

- **Web framework:** Axum (with `utoipa-axum` for OpenAPI integration)
- **Async runtime:** Tokio (multi-threaded)
- **ORM:** Diesel with `diesel-async` and `deadpool` connection pooling
- **Database:** PostgreSQL, at the minimum PostgreSQL version in `AGENTS.md` names or later
- **Message broker:** NATS JetStream (via `async-nats`)
- **Short-lived shared state:** Valkey through `fred` (`aspen_ephemeral`; never durable, see
  Assumptions nothing enforces in `AGENTS.md`)
- **Password hashing:** Argon2
- **Passkeys:** `webauthn-rs`, which links the system OpenSSL
- **ID generation:** UUID v7
- **Serialization:** Serde + `serde_json`
- **OpenAPI generation:** utoipa
- **JSON Schema generation:** schemars
- **TLS:** rustls (the certificate given with `--cert` and `--key`, which `scripts/dev_ca.py` issues
  for development from an authority of its own); PostgreSQL over TLS through OpenSSL
  (`postgres-openssl`, as libpq does), every other service over rustls
- **Signatures and keys:** `aws-lc-rs`, the crypto rustls uses too (federation keys of ML-DSA-65 and
  Ed25519 together and the compact JWS they sign, join-token keys, Web Push's ECDH, HKDF, AES-GCM,
  and VAPID signatures, and the voice server's DTLS and SRTP through `str0m`)
- **Email:** `lettre` over SMTP, written from `askama` templates (`server/templates/email/`), with
  `chrono-tz` for each digest's time zone; see [Email](../architecture/email/index.md)
- **Search:** PostgreSQL full-text search, with `icu_segmenter` (ICU4X, its data compiled in)
  finding the words of text written without spaces between them, Chinese, Japanese, and Thai among
  them, as a message is written (`server/search_text/`); see [Search](../architecture/search.md)
- **Bot command patterns:** `regex`, with `regex-syntax` parsing each pattern so that only the
  subset JavaScript reads alike is accepted (`app::bot_command::pattern`); see
  [Bots](../architecture/bots/index.md)
- **Attachment previews:** `image` (decoders written in Rust), `fast_image_resize`, `moxcms` (colour
  profiles), and `webp` (libwebp, built from source) for pictures, `resvg` for SVGs, drawn by
  `aspen-svg-render` (`server/svg_render/`), a program the API server runs for each one under
  resource limits, behind a seccomp filter it installs on itself (`seccompiler`), with the web
  client's own fonts (`scripts/svg_fonts.py`), and the operator's `ffmpeg` and `ffprobe`, run as
  processes of their own, for videos' posters; see
  [Attachment previews](../architecture/attachment-previews/index.md)
- **Voice media:** `str0m` in the voice server's `voice_media` crate (`voice_media/`), in its RTP
  mode and as an ICE-lite peer, with DTLS and SRTP through `aws-lc-rs`, so the voice server links no
  OpenSSL: media threads, each holding the WebRTC connections of the calls given to it on one UDP
  and one TCP port, that forward each participant's packets to the others as they are; see
  [Voice](../architecture/voice/index.md). It is the fork `[patch.crates-io]` names, whose
  `SdpApi::set_stream_id` moves a section into another stream, with upstream's fixes to
  transport-wide feedback and to resends picked ahead of a release, until str0m releases them. Its
  signalling WebSocket is `yawc`, for permessage-deflate
- **File transfers:** WebRTC data channels between clients, with STUN and a TURN relay in the voice
  server (`turn`, from webrtc-rs, and its `stun` for the gate in front of it)
- **Link previews:** `reqwest` through `aspen_outbound`'s resolver, `html5ever`'s tokenizer for a
  page's metadata, and `psl` (the Public Suffix List) naming the site each link is charged to, whose
  budgets of fetching time a `moka` cache holds (`server/link_preview/`)
- **Plugins:** `wasmtime` running WebAssembly components (`spec/plugin.wit`), with `wasmtime-wasi`
  giving a component's standard library empty system interfaces; see
  [Plugins](../architecture/plugins/index.md)
- **Metrics:** `metrics` with the Prometheus exporter (`aspen_metrics`)
- **Allocator:** jemalloc (`tikv-jemallocator`) in both servers, replacing `malloc` for the whole
  process so C libraries use it too, with its background thread on (`malloc_conf` in each `main.rs`)
  so freed memory returns to the system when a server goes idle; its statistics are exported as
  `aspen_memory_*`
