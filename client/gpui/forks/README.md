# Forks

Dependencies the GPUI client builds from a copy here rather than from crates.io, each through
`[patch.crates-io]` in `client/gpui/Cargo.toml`. A fork changes as little as it can: every change is
marked `Aspen fork:` where it is made, and the commit that imported the fork holds the crate as
published, so `git diff <that commit> -- client/gpui/forks/<crate>` is the whole difference.

## `gpui_renderer_wgpu`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui),
  `crates/gpui_renderer_wgpu`, version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit
  `531fd5df`). Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui_renderer_wgpu 0.3.0 to fork".
- **What differs:** its cosmic-text text system, which Linux and the web build draw with, draws a
  font with a `wght` axis at the weight asked for. Upstream 0.3.0 loads each face once, shapes it at
  the face's own weight and rasterizes it with no variation coordinates, so every weight of a
  variable font draws as its default instance: Inclusive Sans's semibold and bold draw at 400, and
  Intel One Mono, whose default is 300, draws everything light. The fork:
  - loads a variable face once per weight drawn (`instance_for_weight`, keyed by weight in
    `LoadedFontKey`), clamped to its axis, and shapes, measures (`advance`, `typographic_bounds`,
    `font_metrics`), and rasterizes it at that weight (`LoadedFont::weight` and `coords`);
  - resolves a glyph cosmic-text shaped at another weight than its run's font (a variable fallback
    face) to the font drawn at the glyph's weight (`font_id_for_cosmic_id`);
  - answers `font_weight_and_style` with the weight drawn, which the web build's Canvas fallback
    uses to draw the glyphs it supplies at the same weight.

  Faces without a weight axis are chosen and drawn as before. Its manifest is the published one with
  a `[workspace]` table and a `[[test]]` added, both marked.

- **Upstream's own fix:** GPUI's `main` draws variable fonts at the requested weight since
  zed-industries/gpui#313 and #359 (with fallback faces following the weight, which this fork does
  not do). Drop this fork when the client moves to a GPUI release that has them.

### Running its tests

Aspen's tests of the change are `tests/variable_weight.rs`, which reads the client's bundled fonts.
The fork is a workspace of its own, so they run from its directory, against the versions the client
builds:

```sh
cd client/gpui/forks/gpui_renderer_wgpu
cp ../../Cargo.lock .   # ignored; cargo adds the fork's dev-dependencies to it
cargo test --test variable_weight
```

Upstream's unit tests (`src/`) read fixture fonts from the GPUI repository and do not compile here.
Run them, with the fork's sources laid over, in a checkout of GPUI at `v0.3.0` with
`client/gpui/fonts` linked at its root as `fonts`, so `tests/variable_weight.rs` finds its fonts
there too:

```sh
cp -r client/gpui/forks/gpui_renderer_wgpu/{src,tests} <gpui>/crates/gpui_renderer_wgpu/
ln -s "$PWD/client/gpui/fonts" <gpui>/fonts
(cd <gpui> && cargo test -p gpui_renderer_wgpu --all-features)
```

## `markdown`

- **Upstream:** [wooorm/markdown-rs](https://github.com/wooorm/markdown-rs), version 1.0.0 as
  published on crates.io (the `1.0.0` tag, commit `1506572f`). MIT, `license`.
- **Imported in:** the commit "GPUI client: import markdown 1.0.0 to fork": the published manifest,
  sources, and license, without cargo's `Cargo.toml.orig` and `.cargo_vcs_info.json`, its
  `Cargo.lock`, or the README.
- **What differs:** `*` and `_` written against each other open and close as CommonMark's flanking
  rules say. Upstream's `construct::attention::get_sequences` lets either marker open whenever the
  other follows it and close whenever the other precedes it, so `x*_a_*y` nests two emphases where
  CommonMark and micromark-core-commonmark 2.0.4 (which `remark-parse` uses) read `x*`, an emphasis,
  and `*y`. The fork drops those two arms; `~` keeps its exception, as micromark gives it. This is
  what `aspen_client_markup` needs to read a message as the TypeScript client does, and its vectors
  (`spec/markup/trees.json`) hold the two together. Its manifest is the published one with a
  `[workspace]` table and a `[[test]]` added and the dev-dependencies removed (upstream's tests and
  benches, which used them, are not published), each marked.
- **Upstream's own fix:** none yet. Drop this fork when a release of markdown-rs reads these as
  micromark does: run `tests/attention_flanking.rs` against it, and
  `cargo test -p aspen_client_markup` with the `[patch.crates-io]` entry removed.

### Running its tests

`tests/attention_flanking.rs` holds the change, each answer as micromark with
micromark-extension-gfm writes it; upstream 1.0.0 fails three of its five tests. The published unit
tests in `src/` run too. Like `gpui_renderer_wgpu`, it is a workspace of its own:

```sh
cd client/gpui/forks/markdown
cp ../../Cargo.lock .   # ignored
cargo test
```
