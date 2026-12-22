# Rust crates

The root `Cargo.toml` is one workspace of every server-side crate, and `client/gpui/Cargo.toml`
another, of the GPUI client's ([The GPUI client](#the-gpui-client)). Each arrow below is a
dependency in a crate's `Cargo.toml`, pointing from the crate that depends to the crate it depends
on.

## The API server

`aspen-chat-server` is split into three layers, `api` over `app` over `schema`, with crates beneath
`app` that need nothing of it (see Layers in `AGENTS.md`). `api` never reaches past `app` into the
database; `app` never depends on `api`.

```mermaid
flowchart LR
    bin["aspen-chat-server<br/>server/: main, connections,<br/>operator commands"]
    api["aspen_api<br/>server/api: HTTP handlers,<br/>event stream"]
    app["aspen_app<br/>server/app: business logic,<br/>permissions, events"]

    subgraph beneath["Beneath app: needs nothing of it"]
        database["aspen_database<br/>PostgreSQL over TLS, the pool"]
        previews["aspen_previews<br/>pictures, SVGs, and posters"]
        svg_protocol["aspen_svg_render (protocol alone)<br/>what the SVG renderer speaks"]
        search_text["aspen_search_text<br/>the words a message is searched by"]
        plugin_rt["aspen_plugin_runtime<br/>wasmtime, call limits"]
        link_preview["aspen_link_preview"]
        outbound["aspen_outbound<br/>requests to other hosts"]
        webpush["aspen_webpush<br/>RFC 8291 and 8292"]
        fed_core["aspen_federation_core<br/>JWS, gates' policy"]
        email_tpl["aspen_email_templates"]
        ephemeral["aspen_ephemeral<br/>short-lived shared state:<br/>keys, buckets, mana (Valkey)"]
    end

    subgraph foundation["What every layer speaks"]
        wire["aspen_wire<br/>records, requests, events, ids"]
        locale["aspen_locale<br/>catalogue, t!"]
        schema["aspen_schema<br/>generated Diesel schema"]
        message_gen["message_gen<br/>proc macro"]
    end

    shared["The shared crates<br/>(see Every binary)"]

    bin --> api --> app
    bin --> app
    app --> database & previews & search_text & plugin_rt & link_preview & webpush & fed_core & email_tpl & ephemeral
    link_preview --> outbound
    previews --> svg_protocol
    plugin_rt & fed_core & link_preview --> wire
    api & app --> wire & locale
    app --> schema
    wire --> message_gen & schema & locale
    bin & app --> shared
```

- The binary also names `aspen_schema` and `aspen_wire` itself, for its operator commands; those
  edges are left out to keep the layers readable.
- Which shared crate each of these uses is drawn in [Every binary](#every-binary). Besides the
  binary and `app`, `api` uses `aspen_limits` and `aspen_metrics`, and `voice_protocol` and
  `voice_client` for the schemas of their protocols that it serves under `/meta`, and
  `aspen_database` uses `aspen_metrics`.
- `message_gen` turns the one enum in `server/wire/src/message_enum.rs` into each entity's record,
  request bodies, and server events, so `aspen_wire` is where the server and its clients agree.
- `aspen_wire` names `aspen_schema` for the SQL traits of the types it stores (`wire_name_traits!`
  and the rest), which is why the schema sits beneath it rather than only beneath `app`. Those
  traits are its `database` feature, which `app` turns on; the bench and `voice_client` read the
  events without it, so neither builds Diesel.
- `aspen_previews` names the SVG renderer's crate without its `render` feature, for the protocol
  alone (arguments, exit codes, the pixels it writes, and `fit`); the renderer is the program
  `aspen-svg-render`, which it runs ([Every binary](#every-binary)).
- The crates beneath `app` are re-exported from the `app` module that uses each one
  (`app::database`, `app::push::webpush`, `app::federation::jws`), so a path through `app` names it
  wherever it lives.

## Every binary

Six binaries come out of the workspace. The crates they share are the protocol between the API
server and the voice server, and the plumbing every server needs.

```mermaid
flowchart TB
    subgraph bins["Binaries"]
        chat["aspen-chat-server"]
        voice_server["voice_server<br/>rooms, signalling, STUN and TURN"]
        migrate["aspen-migrate<br/>migrations and their registry"]
        bench["aspen-bench<br/>(crate aspen_bench): load generator"]
        ul["aspen-ul<br/>a deployment in one program"]
        svg_render["aspen-svg-render<br/>draws one SVG behind its sandbox"]
    end

    app["aspen_app<br/>(and everything beneath it)"]
    database["aspen_database"]
    search_text["aspen_search_text"]
    voice_protocol["voice_protocol<br/>join tokens, control, signalling"]
    voice_media["voice_media<br/>media threads, the synthetic peer"]
    str0m[/"str0m (crates.io)<br/>WebRTC, crypto through AWS-LC"/]
    resvg[/"resvg (crates.io)<br/>parsing and drawing SVGs"/]
    seccompiler[/"seccompiler (crates.io)<br/>its seccomp filter"/]
    voice_client["voice_client<br/>the mobile apps' call engine"]
    limits["aspen_limits<br/>limit format, GCRA, trusted proxies"]
    metrics["aspen_metrics<br/>Prometheus exporter, jemalloc stats"]
    sockets["aspen_sockets<br/>dual-stack listeners"]
    tls["aspen_tls<br/>TLS files, NATS connections"]
    bus["aspen_bus<br/>the message bus: subjects,<br/>streams, buckets"]
    config_values["aspen_config_values<br/>lists and tables in settings"]
    bench_protocol["aspen_bench_protocol<br/>seeding and suspension messages"]
    wire["aspen_wire<br/>the events, without their database impls"]
    message_gen["message_gen<br/>proc macro: #[sent]"]

    chat --> app & voice_protocol & limits & bus & metrics & sockets & bench_protocol
    chat -- "through aspen_api,<br/>for its schema" --> voice_client
    ul --> chat & voice_server & migrate & app & bus & sockets
    app --> database & voice_protocol & tls & bus & config_values & bench_protocol
    voice_server --> voice_protocol & voice_media & limits & bus & metrics & sockets & tls & config_values
    migrate --> database & search_text
    bench --> voice_protocol & voice_media & limits & bus & metrics & bench_protocol & wire
    voice_media --> voice_protocol & sockets & str0m
    svg_render --> resvg & seccompiler
    voice_client --> voice_protocol & wire
    voice_protocol --> limits & message_gen
    wire --> message_gen
    limits --> bus
    database --> metrics
```

- `voice_protocol` is the whole contract between the two servers: the join token the API server
  signs and the voice server checks, the reports and commands they exchange over NATS, and the
  signalling frames clients exchange with the voice server.
- `voice_media` is the voice server's media: threads holding str0m connections, forwarding between
  them, and filling the audio slots. Its `peer` feature is a synthetic str0m client, which
  `voice_server`'s `estimate-capacity` and the bench's simulated participants run on. str0m is drawn
  because it is the one crate outside the workspace the voice server's media is built on; see
  [Voice](../architecture/voice/voice-server.md#media-threads).
- `aspen-svg-render` needs nothing of the workspace: the API server (and `aspen-ul`, which carries
  it) runs it as a program, once for each SVG, under resource limits, and it installs a seccomp
  filter on itself before reading the SVG. resvg and seccompiler are drawn as the crates outside the
  workspace it is built on. See [SVGs](../architecture/attachment-previews/svgs.md).
- `voice_client` is the call engine the mobile apps run natively, shared by both: it drives each
  platform's WebRTC, HTTP, and WebSockets through interfaces the iOS and Android layers implement,
  and speaks `voice_protocol`'s signalling frames to the voice server, and reads the API server's
  events as `aspen_wire` writes them, which is why it depends on those two crates alone. The apps
  link it through its Swift and Kotlin bindings (its `uniffi-bindgen` binary, behind the `bindgen`
  feature, generates those). The API server depends on it only for the JSON Schema of the snapshot
  the apps' web views read of it (`call_bridge_schema.json`), which it serves under `/meta`; so that
  this builds no FFI library into the server, the crate declares only the `lib` crate type, and the
  apps' builds ask for `staticlib` or `cdylib` by name.
- `aspen-migrate` needs the database connection, and `aspen_search_text` for the migration that
  found the words of every message written before `search_text` existed, at the version the server
  finds them with; its migrations are its own (`migrate/src/migrations/`), and `aspen_schema` is
  regenerated from the database they make.
- `aspen-bench` drives a deployment through its public API and the voice servers, and reads both
  servers' metrics by the names `aspen_metrics` gives them. The population it plans is written into
  the database by `aspen-chat-server bench seed`; `aspen_bench_protocol` is the plan and the
  manifest the two exchange. It decodes the events it acts on as `aspen_wire`'s types. See
  [Benchmarking](../architecture/benchmarking.md).

## Outside the workspace

Some Rust is built on its own, for another target or because it links what the servers must not
need.

```mermaid
flowchart LR
    wit[/"spec/plugin.wit<br/>the plugin interface"/]
    plugin_rt["aspen_plugin_runtime<br/>(host side, wasmtime)"]
    subgraph plugins["Example plugins: wasm32-wasip2, a workspace each"]
        word_filter["plugins/word_filter"]
        forum["plugins/forum"]
        calendar["plugins/calendar"]
        blackjack["plugins/blackjack"]
    end
    capture["aspen_capture<br/>client/packages/desktop/native/capture<br/>libobs, PipeWire, ScreenCaptureKit"]
    desktop["@aspen/desktop"]
    voice_server["voice_server"]

    plugin_rt -- "wasmtime bindgen" --> wit
    word_filter & forum & calendar & blackjack -- "wit-bindgen" --> wit
    desktop -- "spawns" --> capture
    capture -- "WebRTC capture connection<br/>(str0m, through the desktop's offers)" --> voice_server
```

- Plugins and the server share nothing but `spec/plugin.wit`; a plugin is a WebAssembly component
  the operator installs, and `aspen_plugin_runtime` runs it. See
  [Plugins](../architecture/plugins/index.md).
- `aspen_capture` is the desktop app's helper process for game and window capture, built by
  `pnpm build:native` in `client/packages/desktop`, since it links libobs. It sends to the voice
  server as a str0m WebRTC peer of its own (the capture connection), answering the offers the
  desktop app passes it, its DTLS and SRTP through str0m's Rust crypto. See
  [Client packages](client.md).

## The GPUI client

`client/gpui` is a workspace of its own: a client written with Zed's GPUI, built natively for Linux,
macOS, Windows, iOS, and Android, and for `wasm32-unknown-unknown` to draw on a canvas in a browser.
It needs a newer Rust than the servers, which its own `rust-toolchain.toml` pins. It shares crates
with the root workspace by path, and builds crates from forks kept beside it: thirteen that
`[patch.crates-io]` puts in place of the published ones, and GPUI's Android platform, which the
Android shell names by path.

```mermaid
flowchart TB
    subgraph gpui_shells["Shells"]
        gpui_desktop["aspen-desktop<br/>client/gpui/desktop:<br/>Linux, macOS, Windows, iOS"]
        gpui_web["aspen-web<br/>client/gpui/web: wasm32,<br/>drawn on a canvas"]
        gpui_worker["aspen-worker<br/>client/gpui/worker: wasm32, the web<br/>build's work off the page's thread"]
        gpui_android["aspen-android<br/>client/gpui/android: the native<br/>library the APK loads"]
    end
    gpui_app["aspen_gpui<br/>client/gpui/app: the views"]
    gpui_io["aspen_client_io<br/>client/gpui/io: HTTP, WebSockets, timers:<br/>tokio natively, the browser on the web"]
    gpui_core["aspen_client_core<br/>client/gpui/core: the store, sync,<br/>strings, no UI"]
    gpui_markup["aspen_client_markup<br/>client/gpui/markup: a message's Markdown"]
    gpui_pictures["aspen_client_pictures<br/>client/gpui/pictures: pictures decoded<br/>to the frames GPUI draws"]
    gpui_attributions["aspen_attributions<br/>client/gpui/attributions: what a build<br/>ships, listed by its build script"]
    gpui_api["aspen_client_api<br/>client/gpui/api: generated<br/>from openapi.yaml"]
    gpui_accesskit_dom["accesskit_dom<br/>client/gpui/accesskit_dom: the accessibility<br/>tree as a page's elements"]
    gpui_kit[/"gpui-kit (crates.io)<br/>GPUI 0.3.0's controls"/]
    gpui_webrtc["aspen_client_webrtc<br/>client/gpui/webrtc: the call engine's<br/>WebRTC, through a C shim, or<br/>the browser's on the web"]
    gpui_media["aspen_client_media<br/>client/gpui/media: sounds and videos<br/>read by range, played in step"]
    gpui_spelling["aspen_client_spelling<br/>client/gpui/spelling: the system's spell<br/>checker, on a thread of its own"]
    libwebrtc[/"libwebrtc<br/>Google's, built from source by<br/>scripts/webrtc_build.py"/]

    subgraph gpui_browser["Pages inside the app: players, plugins' views"]
        gpui_helper["aspen-browser<br/>client/gpui/browser: the helper<br/>process, CEF off screen"]
        gpui_browser_protocol["aspen_browser_protocol<br/>client/gpui/browser_protocol:<br/>what app and helper say"]
        gpui_embed_shell["aspen_embed_shell<br/>client/gpui/embed_shell: the shell<br/>page and the plugin bridge"]
        cef[/"cef (crates.io)<br/>CEF's binary distribution"/]
    end

    subgraph gpui_forks["client/gpui/forks: patched in, or named by path"]
        fork_gpui[/"gpui<br/>GPUI 0.3.0: lines laid out by cluster,<br/>upstream's fixes to drops and clicks"/]
        fork_renderer[/"gpui_renderer_wgpu<br/>variable fonts drawn at the weight<br/>asked for, COLRv1 glyphs painted"/]
        fork_cosmic[/"cosmic-text<br/>lines shaped whole, each grapheme<br/>in the face that draws it"/]
        fork_harfrust[/"harfrust<br/>Bengali's ra-phala<br/>formed as HarfBuzz forms it"/]
        fork_gpui_base[/"gpui-base<br/>the message box's selections<br/>by cluster, arrows by paragraph,<br/>popovers named or a menu's"/]
        fork_gpui_component[/"gpui-component<br/>Close named in the app's language,<br/>icon buttons' tooltips their names,<br/>overlays below the title bar"/]
        fork_accesskit_atspi[/"accesskit_atspi_common<br/>landmarks, disabled controls,<br/>and live regions said to AT-SPI"/]
        fork_accesskit_unix[/"accesskit_unix<br/>nodes said gone and back<br/>as libatspi reads it"/]
        fork_platform_apple[/"gpui_platform_apple<br/>shaped as on Linux,<br/>drawn by Core Text"/]
        fork_platform_macos[/"gpui_platform_macos<br/>AppKit windows hidden<br/>in the Dock and shown again"/]
        fork_accesskit_macos[/"accesskit_macos<br/>headings and scroll areas<br/>said as VoiceOver knows them"/]
        fork_platform_linux[/"gpui_platform_linux<br/>Wayland and X11 windows<br/>hidden and shown again"/]
        fork_platform_web[/"gpui_platform_web<br/>no graphics said in the app's words,<br/>the canvas read through elements"/]
        fork_platform_android[/"gpui_platform_android<br/>GPUI on Android, from pgpui:<br/>keyboard, insets, back, accessibility"/]
        fork_accesskit_android[/"accesskit_android<br/>no event sent while<br/>accessibility is off"/]
        fork_markdown[/"markdown<br/>markdown-rs, reading * and _<br/>as micromark does"/]
        fork_isomp4[/"symphonia-format-isomp4<br/>MP4's composition offsets,<br/>key frames, and edit lists read"/]
    end

    subgraph gpui_root["From the root workspace"]
        gpui_wire["aspen_wire<br/>records, requests, events, ids"]
        gpui_locale["aspen_locale<br/>pseudo-locales"]
        gpui_limits["aspen_limits<br/>the device puzzle"]
        gpui_voice_client["voice_client<br/>the call engine"]
    end

    gpui_desktop & gpui_web --> gpui_app & gpui_io & gpui_kit
    gpui_web --> gpui_core
    gpui_web -- "asks, in a worker" --> gpui_worker
    gpui_worker --> gpui_pictures & gpui_limits
    gpui_app & gpui_io --> gpui_pictures
    gpui_pictures --> gpui_core
    gpui_app --> gpui_core & gpui_io & gpui_markup & gpui_api & gpui_wire & gpui_kit
    gpui_app --> gpui_browser_protocol & gpui_embed_shell & gpui_webrtc & gpui_voice_client & gpui_media
    gpui_app --> gpui_attributions & gpui_spelling
    gpui_spelling --> gpui_core
    gpui_desktop -- "build script and run time" --> gpui_attributions
    gpui_helper --> gpui_browser_protocol & gpui_embed_shell & cef
    gpui_browser_protocol --> gpui_embed_shell
    gpui_io --> gpui_core & gpui_media & gpui_voice_client
    gpui_core --> gpui_api & gpui_wire & gpui_locale & gpui_limits
    gpui_api --> gpui_wire
    gpui_webrtc --> gpui_voice_client & gpui_media & libwebrtc
    gpui_media -- "through symphonia" --> fork_isomp4
    gpui_voice_client --> gpui_wire
    gpui_markup --> fork_markdown
    gpui_kit -- "in a browser" --> fork_platform_web
    fork_platform_web --> fork_renderer & gpui_accesskit_dom
    gpui_kit -- "through gpui_platform's<br/>Linux backend" --> fork_platform_linux
    fork_platform_linux --> fork_renderer
    gpui_kit -- "through gpui_platform's<br/>macOS backend" --> fork_platform_macos
    fork_platform_macos --> fork_platform_apple & fork_accesskit_macos
    gpui_app -- "the macOS<br/>accessibility driver" --> fork_accesskit_macos
    gpui_kit -- "through gpui_platform's<br/>iOS backend" --> fork_platform_apple
    gpui_desktop -- "its run-time shaders" --> fork_platform_apple
    gpui_app -- "the text checks on macOS" --> fork_platform_apple
    fork_platform_apple -- "its text system,<br/>without the renderer" --> fork_renderer
    gpui_kit --> fork_gpui_base & fork_gpui_component
    fork_gpui_component --> fork_gpui_base
    fork_platform_linux --> fork_accesskit_unix --> fork_accesskit_atspi
    fork_renderer --> fork_cosmic
    fork_cosmic --> fork_harfrust
    gpui_android --> gpui_app & gpui_io & gpui_kit & fork_platform_android
    fork_platform_android --> fork_renderer & fork_accesskit_android
    gpui_kit & fork_gpui_base & fork_gpui_component & fork_renderer & fork_platform_linux & fork_platform_macos & fork_platform_apple & fork_platform_web & fork_platform_android --> fork_gpui
```

- `aspen_client_core` is to the GPUI client what `@aspen/protocol` is to the TypeScript one, and
  holds to it through the vectors in `spec/` both run. `aspen_client_io` gives it the platform's
  I/O, so the core is the same on every platform and tested without one.
- `aspen_client_api`'s build script reads `openapi.yaml` at the repository root, the document
  `aspen-chat-server --gen-openapi-schema` writes, and uses `aspen_wire`'s own types for every
  schema `aspen_wire` defines ([Client packages](client.md#schemas-join-the-server-and-the-client)).
- `aspen_wire` is built without its `database` feature, `aspen_locale` without `layer`, and
  `aspen_limits` without `rates`, so none of them brings the server's Diesel, axum, or NATS into the
  client: the core reads the pseudo-locales from `aspen_locale` and solves a device credential's
  puzzle with `aspen_limits`.
- The app never links CEF: on the desktop it spawns `aspen-browser` the first time a page needs
  showing and speaks `aspen_browser_protocol` to it over the helper's standard input and output
  (`aspen_gpui` names the protocol on the desktop alone). `aspen_embed_shell` is the page the helper
  frames each page in, and the plugin bridge's script, with nothing of CEF's, so another host of the
  shell (a phone's system web view) needs only its own transport.
- The forks, what each changes, and how to run their tests are in `client/gpui/forks/README.md`.
  `aspen_gpui` also names `gpui_renderer_wgpu` for its tests, which draw text with it, and
  `gpui_platform_apple` for the same tests on macOS, whose glyphs Core Text draws.
  `gpui_platform_android` is a path dependency of `aspen-android` rather than a patch, so the
  workspace excludes it, and it draws with `gpui_renderer_wgpu` and gives GPUI's accessibility tree
  to `accesskit_android`.
