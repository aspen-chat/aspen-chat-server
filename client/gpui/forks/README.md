# Forks

Dependencies the GPUI client builds from a copy here rather than from crates.io, each through
`[patch.crates-io]` in `client/gpui/Cargo.toml`. A fork changes as little as it can: every change is
marked `Aspen fork:` where it is made, and the commit that imported the fork holds the crate as
published, so `git diff <that commit> -- client/gpui/forks/<crate>` is the whole difference.

## `gpui`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui), `crates/gpui`,
  version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit `531fd5df`). Apache-2.0,
  `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui 0.3.0 to fork": the published manifest,
  sources, tests, documents, resources, test fonts, and licence, without cargo's `Cargo.toml.orig`
  and `.cargo_vcs_info.json` or upstream's examples, but for the one picture a unit test in
  `src/platform.rs` includes.
- **What differs:** two of upstream's fixes from after 0.3.0, taken as upstream wrote them, with
  their tests, in `Window::dispatch_event`'s choice of the input modality, which decides whether
  anything reads as hovered (a hitbox reads as not hovered while the last input was a key):
  - zed-industries/gpui#323 (`fd49cbf2`): a file dragged in from another application counts as the
    pointer's input. 0.3.0 leaves the modality as it was, so a file dropped after typing (into the
    message box, say) lands on nothing and is lost.
  - zed-industries/gpui#356 (`0a57241c`): a mouse button's release counts as the pointer's input,
    and every other event is named in the match rather than by a wildcard. 0.3.0 drops a click when
    a key is pressed, or repeats, while the button is down.

  And Aspen's own:
  - `Window::set_base_text_style`, a text style every element's style is refined over, which reaches
    what a view's own style cannot, such as the overlays gpui-kit draws beside the view. The client
    sets its font fallback with it.
  - `Window::with_text_scale` and `TextScale`, which scale the text drawn within part of a window:
    each font size in rems by a factor, and its line height by that and a further one, leaving sizes
    in pixels, spacing, and pictures as they are. The message list draws messages at the reader's
    message text size and spacing with it.
  - In `elements/list.rs`, what the message list needs to hold the view still.
    `ListState::scroll_to_center_item` holds an item in the middle of the view through every layout,
    whatever changes around or inside it, until a scroll lets it go (a message jumped to).
    `ListState::shrinking_keeps_bottom_edge` makes a list scrolled anywhere but its end keep its
    bottom edge as it loses height (to a growing draft), even in the frame its items are remeasured,
    when the move waits until the top item is measured. `ListState::laid_out_scroll_top` says where
    the last layout put the top of the view, which `logical_scroll_top` does not say of a list
    aligned to its bottom and pinned to its end (it answers the item count), and `bounds_for_item`,
    `item_is_above_viewport`, and `item_is_below_viewport` answer from it, `bounds_for_item` for
    items above the view too once measured. `ListState::hold_end` turns a list pinned to its end
    into one held at the item at the top of the view, so items spliced in after the end come below
    the view (a page read below a window short of the latest). `ListState::scroll_to_reveal_item`
    reveals from where the view was laid out, so a list pinned to its end does not jump, and
    revealing the last item of a list aligned to its bottom pins it to its end, as scrolling there
    does (the End key). Upstream has none of these.
  - In the accessibility tree a frame writes (`Interactivity::write_a11y_info`): a control pressed
    on mouse down rather than on click (a button, link, check box, tab, menu item, option, and the
    like, `pressed_like_a_button`) offers the Click action, which GPUI answers by pressing it at its
    centre; 0.3.0 offers it only for click listeners, so a screen reader finds no way to press
    gpui-kit's menu triggers, selects, and tabs. And a div given the label role is named by its
    `aria_label`, set as its value: AccessKit's adapters name a label by its value alone, so 0.3.0
    reads every such div as empty.
  - An element with click listeners answers the Click action by calling them, as Enter from the
    keyboard does (`press_click_listeners_from_a11y`). 0.3.0 presses the pointer at the element's
    centre, which lands on nothing, or on something else, when the element is scrolled out of its
    view or covered, so a screen reader cannot press a check box below the fold of a dialog.
  - `Window::attach_a11y_adapter` (with `test-support`) hands a headless window's accessibility tree
    to an adapter, as a platform window hands its own, so the client's `a11y` driver reads it back
    through AT-SPI.

  Its manifest is the published one with a `[workspace]` table added and the `[[example]]` targets,
  whose sources are not imported, removed, each marked.

- **Upstream's own fix:** both of upstream's are on GPUI's `main`, unreleased; Aspen's own are not
  upstream. Drop this fork when the client moves to a GPUI release that has them and no other change
  here is left; `gpui_renderer_wgpu` and `gpui_platform_android` move with it.

### Running its tests

Upstream's unit tests (`src/`), these among them, read fonts and test helpers from elsewhere in the
GPUI repository and do not compile here. Run them with the fork's sources laid over a checkout of
GPUI at `v0.3.0`:

```sh
cp client/gpui/forks/gpui/src/window.rs <gpui>/crates/gpui/src/
cp client/gpui/forks/gpui/src/elements/div.rs client/gpui/forks/gpui/src/elements/list.rs \
  <gpui>/crates/gpui/src/elements/
cp client/gpui/forks/gpui/src/platform/test/window.rs <gpui>/crates/gpui/src/platform/test/
(cd <gpui> && cargo test -p gpui --features test-support --lib -- \
  test_external_file_drop_after_key_down key_down_does_not_cancel_mouse_click test_aspen_)
```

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

  It also loads a face without 'm' as a member of a font's fallback chain (`FaceRole`), which
  upstream drops from the chain along with every family it cannot be the primary font of: Noto Color
  Emoji, and Arabic or Devanagari faces with no Latin.

  Faces without a weight axis are chosen and drawn as before. Its manifest is the published one with
  a `[workspace]` table and a `[[test]]` added, both marked.

- **For Android:** `CosmicTextSystem::new_with_font_dirs`, which `gpui_platform_android` builds its
  text system with, reads the fonts of the directories it is given (`/system/fonts`, which fontdb
  does not search on Android) into a font system in the device's locale, so a script's fallback face
  is chosen as the device's language would (Han in Japanese, Korean, or Chinese). A text system made
  by it draws a family that none of its fonts has in its system font
  (`missing_families_use_system_font`), as Android does: none of the families GPUI's fallback stack
  names is on Android, and GPUI panics when no family in the stack resolves. The other constructors
  report a missing family as before.

- **COLRv1 colour glyphs:** swash draws `COLR` version 0 layers and bitmap strikes but not version 1
  paint graphs, so every emoji of a COLRv1-only font (Android's from 13 on, and Google's COLRv1
  build some Linux distributions install) is drawn blank. `src/colr.rs` paints them: skrifa (through
  cosmic-text) walks the glyph's paint graph at the face's variation coordinates, and each step is
  painted into a tiny-skia pixmap: transforms, clips to a glyph outline or a box, solid fills,
  linear, radial, and sweep gradients with pad, repeat, and reflect, and layers composited with
  every COLRv1 composite mode. `render_glyph_image` asks it first for an emoji glyph, and a glyph
  with no COLRv1 paint (a COLRv0 or bitmap one) goes to swash as before. What it does not do:
  - the foreground colour (palette index `0xFFFF`) is black, since GPUI gives a colour glyph no text
    colour, and only the first palette is used, so a font's dark palette is never chosen;
  - a radial gradient whose radius goes negative is cut where it reaches zero, which is exact for
    pad and changes the period of repeat and reflect;
  - a glyph without a clip box is drawn within its advance, from the descent to the ascent, and a
    glyph wider or taller than 2048 pixels is left to swash.

  Its manifest names `tiny-skia`, marked. `tests/colr.rs` draws `tests/colr/aspen-colr-test.ttf`,
  which `tests/colr/build.py` writes with fontTools, and a COLRv1 and a bitmap emoji font where one
  is installed (or named by `ASPEN_COLRV1_EMOJI_FONT`).

- **Upstream's own fix:** GPUI's `main` draws variable fonts at the requested weight since
  zed-industries/gpui#313 and #359 (with fallback faces following the weight, which this fork does
  not do). It does not draw COLRv1 paint graphs: since zed-industries/gpui#417 it draws such a
  glyph's outline in the text colour, and zed-industries/gpui#86, open, asks for colour. Drop this
  fork when the client moves to a GPUI release that has the weights and draws COLRv1 in colour; run
  `tests/colr.rs` against it first.

### Running its tests

Aspen's tests of the changes are `tests/variable_weight.rs`, which reads the client's bundled fonts,
and `tests/colr.rs`. The fork is a workspace of its own, so they run from its directory, against the
versions the client builds:

```sh
cd client/gpui/forks/gpui_renderer_wgpu
cp ../../Cargo.lock .   # ignored; cargo adds the fork's dev-dependencies to it
cargo test --test variable_weight --test colr
```

Upstream's unit tests (`src/`) read fixture fonts from the GPUI repository and do not compile here.
Run them, with the fork's sources laid over and `tiny-skia` added for `src/colr.rs`, in a checkout
of GPUI at `v0.3.0` with `client/gpui/fonts` linked at its root as `fonts`, so Aspen's tests find
their fonts there too:

```sh
cp -r client/gpui/forks/gpui_renderer_wgpu/{src,tests} <gpui>/crates/gpui_renderer_wgpu/
ln -s "$PWD/client/gpui/fonts" <gpui>/fonts
(cd <gpui> && cargo add -p gpui_renderer_wgpu tiny-skia@0.12 --no-default-features -F std,simd)
(cd <gpui> && cargo test -p gpui_renderer_wgpu --all-features)
```

## `gpui_platform_android`

- **Upstream:** [tridtsatx/pgpui](https://github.com/tridtsatx/pgpui),
  `crates/gpui_platform_android`, published on crates.io as `pgpui-platform-android` version
  0.3.0-pled.2 (commit `d7d21718`): pgpui's Android platform for GPUI, on `GameActivity`.
  Apache-2.0, `LICENSE-APACHE`. pgpui is a fork of GPUI 0.3.0 with upstream's commits to `92da6992`;
  its platform traits are 0.3.0's but for three methods this backend does not depend on.
- **Imported in:** the commit "GPUI client: import pgpui-platform-android 0.3.0-pled.2 to fork": the
  published manifest, sources, Kotlin activity (`kotlin/`, which the APK compiles), README, and
  licence.
- **What differs:**
  - It is built on GPUI 0.3.0 and on `gpui_renderer_wgpu` above, not on pgpui's: the manifest names
    `gpui` and `gpui_renderer_wgpu` at `=0.3.0`, the package is `gpui_platform_android` (the library
    keeps upstream's name, `gpui_android`), and it is not published. GPUI 0.3.0 compiles its
    priority queue only for the desktops and the web, so `src/queue.rs` is GPUI 0.3.0's
    `crates/gpui/src/queue.rs` with its two imports changed, and `rand` is a dependency for it.
  - Its text system reads `/system/fonts` in the device's locale (`system_locale`), through the
    renderer's `new_with_font_dirs`.
  - The soft keyboard (`src/ime.rs`) follows focus from one field to another by the input handler's
    `FocusId`, since GPUI 0.3.0 reports focus gained and lost only between no field and some field;
    compares the field with what the keyboard holds after every frame drawn while a field has focus
    (`ImeBridge::input_handler_set`), since gpui-component reports no edit the app makes (a sent
    message clearing the box) and the keyboard would go on editing the old text; and leaves the
    keyboard alone when a masked field reports a keyboard's edit as bullets of the same shape
    (`ImeState::same_shape`), since sending them back restarts the keyboard's input and loses the
    keys it has not reported yet.
  - Back (`src/back.rs`, and `GpuiActivity`'s `OnBackPressedCallback`) reaches the app as GPUI's
    back gesture: the key, the navigation bar's button, and the predictive back gesture with its
    progress and cancellation, and Android's own back when no element claims it. Upstream reads only
    the back key from the native input queue, which an app targeting Android 16 is never sent, so
    back always finished the activity. An app sets `android:enableOnBackInvokedCallback="true"` so
    that Android 13 to 15 send back the same way; the native queue's back key counts only before 13.
  - `open_url` (`src/browse.rs`) starts an `ACTION_VIEW` intent for the URL, so a link opens in the
    browser, or a `mailto:` address in the mail app; upstream logs that a Kotlin shell would have
    to.
  - Its windows give GPUI's accessibility tree to Android (`src/a11y.rs`) through
    `accesskit_android`'s `InjectingAdapter` on the activity's surface view; upstream keeps the
    platform traits' defaults, which give it to nothing.
  - Its manifest has a `[workspace]` table, `accesskit` and `accesskit_android` for the
    accessibility tree, and dev-dependencies so the queue's and the keyboard arithmetic's tests run
    on the host.
- **Upstream's own fix:** none; pgpui does not take changes back, and GPUI has no Android platform.
  Drop this fork if GPUI gains one.

### Running its tests

Its unit tests (the queue's, and `src/ime_diff_tests.rs`, the keyboard's arithmetic) run on the
host. Like the other forks, it is a workspace of its own:

```sh
cd client/gpui/forks/gpui_platform_android
cp ../../Cargo.lock .   # ignored
cargo test
```

The rest of it builds only for Android, as `client/gpui/android/build.py` builds it.

## `accesskit_android`

- **Upstream:** [AccessKit/accesskit](https://github.com/AccessKit/accesskit), `platforms/android`,
  version 0.7.5 as published on crates.io (commit `c88605b9`): the Android adapter that
  `gpui_platform_android` hands GPUI's accessibility tree to. MIT OR Apache-2.0, `LICENSE-MIT` and
  `LICENSE-APACHE`; the parts derived from the Flutter engine are under `LICENSE.chromium`. The
  package names these files but does not carry them, so they are the repository root's at the same
  commit.
- **Imported in:** the commit "GPUI client: import accesskit_android 0.7.5 to fork": the published
  manifest, sources, Java delegate and the `classes.dex` built from it, changelog, README, and build
  script, with the three licence texts.
- **What differs:** it sends no accessibility event while the system's accessibility manager is
  disabled (`is_accessibility_enabled`, checked in `QueuedEvents::raise`), and none from a host view
  that has left its window. The framework throws when an event is sent while accessibility is off,
  as it is once the service that read the tree has gone (a screen reader turned off, `uiautomator`
  done), and 0.7.5 unwraps that exception, which aborts the app. Its manifest has a `[workspace]`
  table, marked.
- **Upstream's own fix:** AccessKit's adapter skips a host with no parent from 0.9 and checks the
  manager's `isEnabled` before raising events from 0.10, both on `accesskit` 0.25; GPUI 0.3.0 builds
  its tree with 0.24. Drop this fork when the client moves to a GPUI release on `accesskit` 0.25 or
  later, and move to that adapter.

### Running its tests

Upstream publishes no tests for it. It compiles on the host, which `cargo test` checks, and its
change is checked on a device by turning a screen reader on and then off while the app runs:

```sh
cd client/gpui/forks/accesskit_android
cp ../../Cargo.lock .   # ignored
cargo test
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

## `accesskit_atspi_common`

- **Upstream:** [AccessKit/accesskit](https://github.com/AccessKit/accesskit),
  `platforms/atspi-common`, version 0.19.1 as published on crates.io (commit `c88605b9`): the layer
  of AccessKit's Linux adapter (`accesskit_unix` 0.22.1, which `gpui_platform_linux` hands GPUI's
  tree to) that says each node to AT-SPI. MIT OR Apache-2.0, `LICENSE-MIT` and `LICENSE-APACHE`; the
  parts derived from Chromium are under `LICENSE.chromium`. The package names these files but does
  not carry them, so they are the repository root's at the same commit.
- **Imported in:** the commit "GPUI client: import accesskit_atspi_common 0.19.1 to fork": the
  published manifest, sources, changelog, and README, with the three licence texts.
- **What differs:**
  - A landmark says which landmark it is in its `xml-roles` attribute (`landmark_xml_role`), as
    Firefox and Chromium say an ARIA role. AT-SPI has one role for every landmark, so 0.19.1 says
    main, navigation, a region, and the rest alike, and Orca can neither name one nor move to the
    main one.
  - A disabled control that cannot be read-only (a button, a link, a menu item) is neither enabled
    nor sensitive, as Chromium says it. 0.19.1 calls it both, so a screen reader reads a disabled
    button as one it can press.
  - A node inside a live region says so, as a browser says an ARIA live region to AT-SPI: its
    `container-live` attribute names the politeness, and the region itself also says `live`. 0.19.1
    announces a live region's changes but says nothing of it otherwise, so a reader browsing the
    tree cannot tell the announcer from any other group.

  Its manifest has a `[workspace]` table, marked.

- **Upstream's own fix:** none yet. Drop this fork when GPUI's Linux platform moves to an AccessKit
  adapter that says both; run its tests against it first.

### Running its tests

`node::aspen_tests` holds the changes; upstream's unit tests run beside them. It is a workspace of
its own:

```sh
cd client/gpui/forks/accesskit_atspi_common
cp ../../Cargo.lock .   # ignored
cargo test
```

The client's `a11y` driver reads both through AT-SPI, as a screen reader does.

## `gpui-component`

- **Upstream:** [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit), `crates/component`,
  version 1.0.0 as published on crates.io (commit `9c586e3a`): gpui-kit's components, which
  `gpui-kit` re-exports as `gpui_kit::component`. Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui-component 1.0.0 to fork": the published
  manifest, build script, sources, tests, locales, README, and licence, without cargo's
  `Cargo.toml.orig` and `.cargo_vcs_info.json` or its `Cargo.lock`.
- **What differs:**
  - The Close buttons it draws on dialogs, sheets, alerts, and notifications are named by
    `set_close_label`, which the client calls with its own word in the language it shows
    (`language.rs`); 1.0.0 names them "Close" in every language.
  - An icon-only `Button`'s name and its tooltip are one text: a name given alone
    (`accessibility_label`) is shown as its tooltip too, and a tooltip differing from the name fails
    a debug assertion; a hint goes in `accessibility_description`, which is new. A tooltip that
    repeats the name is not said again as the description. 1.0.0 shows no tooltip for a button named
    alone and says a differing tooltip after the name, so a pointer and a screen reader can be told
    different things.

  Its manifest has a `[workspace]` table, marked.

- **Upstream's own fix:** none yet. Drop this fork when a release of gpui-kit names its Close
  buttons in the app's language, and call what it offers from `language.rs`, and keeps an icon-only
  button's name and tooltip one text.

### Running its tests

Its unit tests read assets, themes, and fixtures from elsewhere in the gpui-kit repository and do
not compile here. Run them with the fork's changed sources laid over a checkout of gpui-kit at
`9c586e3a`, with the client's toolchain:

```sh
cp client/gpui/forks/gpui-component/src/{lib.rs,alert.rs,sheet.rs,notification.rs} \
  <gpui-kit>/crates/component/src/
cp client/gpui/forks/gpui-component/src/dialog/dialog.rs <gpui-kit>/crates/component/src/dialog/
cp client/gpui/forks/gpui-component/src/button/button.rs <gpui-kit>/crates/component/src/button/
(cd <gpui-kit> && cargo +1.100.0 test -p gpui-component --features test-support --lib -- \
  button:: dialog:: alert:: sheet:: notification::)
```
