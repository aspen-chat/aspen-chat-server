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
