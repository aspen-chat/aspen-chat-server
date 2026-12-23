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
  - Text stands in a line of 1.5 times its size, and each step of the text scale (`text_xs` to
    `text_3xl`) sets the line height Tailwind gives it with its size, so rows are as tall as the
    TypeScript client's. 0.3.0 has the golden ratio throughout, and a step sets its size alone.
  - In `elements/list.rs`, what the message list needs to hold the view still.
    `ListState::scroll_to_center_item` holds an item in the middle of the view through every layout,
    whatever changes around or inside it, until a scroll lets it go (a message jumped to);
    `ListState::scroll_to_center_item_below` centres what lies below a space the item keeps at its
    top (the gap above a message's row). `ListState::remeasure_items` keeps the share of the item at
    the top that a `ListState::remeasure` not yet laid out asked for, where upstream's goes back to
    the offset from before (the message spacing changed, and a row's group with it).
    `ListState::shrinking_keeps_bottom_edge` makes a list scrolled anywhere but its end keep its
    bottom edge as it loses height (to a growing draft), even in the frame its items are remeasured,
    when the move waits until the top item is measured, and judges changes of height within 250 ms
    of one another as one, by what they lost or gained in all; `ListState::take_bottom_edge_kept`
    tells how far those moves took the view, and `ListState::is_pinned_to_end` whether the list is
    pinned to its end, for the message list's scroll diagnostics. `ListState::laid_out_scroll_top`
    says where the last layout put the top of the view, which `logical_scroll_top` does not say of a
    list aligned to its bottom and pinned to its end (it answers the item count), and
    `bounds_for_item`, `item_is_above_viewport`, and `item_is_below_viewport` answer from it,
    `bounds_for_item` for items above the view too once measured. `ListState::hold_end` turns a list
    pinned to its end into one held at the item at the top of the view, so items spliced in after
    the end come below the view (a page read below a window short of the latest). A scroll after a
    splice and before the next layout moves from where the view was, the items spliced in or out
    before it counted (a page arriving as the reader scrolls); upstream's moves from the item now at
    the old index. `ListState::scroll_to_reveal_item` reveals from where the view was laid out, so a
    list pinned to its end does not jump, and revealing the last item of a list aligned to its
    bottom pins it to its end, as scrolling there does (the End key); an item already wholly in view
    is left where it is, the view unchanged, so a list pinned to its end stays pinned when the
    keyboard focuses an item in view. A list aligned to its bottom and pinned to its end stays where
    it is while a finger is on it or its scrollbar's thumb is held, whatever grows or is added
    below, and goes to its end once let go of (`Window::is_touch_down` tells a list whose element
    was gone by then); one sent to its end, or whose view changes size, goes there all the same.
    `ListState::overscroll` says what scrolling past an end does: `Overscroll::Stops`, as upstream's
    list stops, or `Overscroll::Elastic`, under which a trackpad's precise scrolling past an end
    stretches it like a rubber band, drawing the items displaced while their places stay as laid out
    (`ListState::drawn_stretch`), and the stretch springs back once the gesture ends or pauses, as
    `NSScrollView` does. A wheel's notches stretch nothing, given in lines or, as browsers on a Mac
    give them, in pixels (`ScrollSource::Notches`, `ScrollEvent::is_continuous`). Upstream has none
    of these.
  - Lines laid out from their clusters (`src/text_system/clusters.rs`), where the text system gives
    each glyph's pen position and advance (`GlyphMetrics`, carried in `ShapedGlyphs`; the
    cosmic-text text system below gives them, on every platform but Windows, whose text system does
    not and lays out as upstream does). GPUI takes from the shaper only each cluster's glyphs and
    width: clusters start on grapheme boundaries, levels come from the bidi algorithm (UAX #9, with
    ICU4X's classes), a wrapped line is broken in reading order at UAX #14's opportunities, with
    trailing spaces hanging, and each row is reordered on its own (L1 and L2) and drawn from its
    first glyph's pen (`LineLayout::pen_at`). Upstream wraps the drawn line from left to right in
    the order the platform's bidi put it, so a right-to-left paragraph's first row holds its last
    words, and a right-to-left run cut by a wrap reads backwards.
  - Carets, hit tests, selections, and arrow-key neighbours answered from the same clusters, by
    grapheme and in either direction: `ShapedLine::x_for_index`, `index_for_x`,
    `closest_index_for_x` (the boundary whose caret is drawn nearest, so a press where the text
    changes direction puts the caret where the press was), `selected_spans`, `arrow_neighbor`, and
    `is_rtl`, and on `WrappedLineLayout` its own `position_for_index` and `index_for_position`,
    `selection_bounds` (one box per run of adjacent selected clusters in each row, reaching up and
    down to the ink of the row's glyphs, measured by `TextSystem::glyph_ink`), `arrow_neighbor`,
    `is_rtl`, and `row_ranges`. `arrow_neighbor` moves as Chromium moves a caret in a line whose
    direction is `auto`: in logical order, forward towards the paragraph's end. Upstream answers by
    glyph, left to right. A line whose length is not its text's (`ShapedLine::with_len`, which
    gpui-base's input gives rows it measures itself) is answered as upstream answers it.
  - A text element places carets and hits, and draws selections, where its rows are drawn when they
    are aligned (`text-align`): `TextLayout` keeps the alignment it was painted with, and
    `position_for_index`, `index_for_position`, the new `closest_index_for_position` (the boundary a
    caret goes to), and the new `selection_bounds` (`WrappedLineLayout::selection_bounds` for each
    line, in window coordinates) move each row by `WrappedLineLayout::row_offset`. Upstream answers
    as if every row were at the left, so a link in a right-aligned line answers a click in the wrong
    place and an emoji drawn over its room lands beside it. A point where two lines meet is the
    lower one's, whose carets start there; upstream gives it to the upper one, past its last row, so
    a word double-clicked and dragged from into the next line selected others.
  - `TextLayout::row_bounds` answers where a range is drawn, a box for each row it reaches, which
    the positions of its ends do not say of right-to-left and bidirectional text.
  - `TextLayout::set_selected` draws what of a text is selected, on a ground and in an ink of its
    own, as Chromium draws `::selection`: over the lines, the grounds, and over those each line
    again with its selected runs in the ink (`WrappedLine::paint_selected`,
    `ShapedLine::paint_selected`), from the same shaped glyphs and clipped to each ground it
    reaches. Upstream draws text in one ink per run, selected or not.
  - A glyph is decorated (its colour, underline, strikethrough, and background) by the run its own
    byte is in (`RunsByByte` in `text_system/line.rs`). Upstream walks the runs forward as it walks
    the glyphs, which come in visual order, so in right-to-left and bidirectional text a run's
    colour falls on other glyphs than its own.
  - An underline, strikethrough, or background that crosses rows, or reaches a line's end, is placed
    from where each row starts as aligned. Upstream places it from the text's left edge, so under
    centred or right-aligned text it covers other glyphs than its own.
  - The spaces a left-to-right row breaks at hang past the row's width (`Clusters::row_of`), as a
    browser's do. 0.3.0 counts them, so in a centred or right-aligned paragraph every row but the
    last stands off its line by a space.
  - A run of text takes room beyond its glyphs where its `TextRun::spacing` (`RunSpacing`) says:
    after each of its grapheme clusters, as CSS's `letter-spacing` (`TextStyle::letter_spacing`,
    which `Styled::letter_spacing` sets and `TextStyle::run_spacing` gives a run), and at its two
    ends, as an inline box's padding and border (the client's inline code). The room is added to the
    clusters' widths (`Clusters::space`), so wrapping, carets, hit tests, and selections count it
    with the cluster it is added to; a run's ends fall on the lines it starts and ends in, at the
    logical start and end of right-to-left text, and the layout cache tells lines apart by their
    spacing. Where the text system gives no glyph metrics (Windows), no room is added. A
    `LineWrapper` counts the room its `set_letter_spacing` gives after each grapheme cluster, for
    those that wrap text measured character by character. Upstream has no spacing: text takes its
    glyphs' advances alone. `clusters::tests`, `spacing_tests`, and
    `line_wrapper::tests::test_aspen_letter_spacing_wraps` hold it.
  - What is drawn over the window (`deferred`: a dialog, a menu, a popover) is painted in the text
    style it was laid out in (`Window::paint_deferred_draws`). 0.3.0 lays it out in the style of the
    element that deferred it but paints it in none, and text is aligned as it is painted, so in a
    right-to-left interface a dialog's text keeps to the left, its title under its Close button. The
    app's `dialogs::` tests hold it.
  - `Window::laid_out_stroke` and `Window::laid_out_measure` answer what layout makes of a border's
    width and of a measured length at the window's scale, as `Window::pixel_snap` does for an
    authored length, so a height that must equal a sum of laid out lengths can add them up.
  - `LineWrapper::break_indices` finds break opportunities with ICU4X's dictionary segmenter, so
    Thai, Lao, Khmer, and Myanmar break between words; upstream's breaks them only at spaces. It
    allows none after a slash before a letter or a mark of ASCII, as Chromium does, so an address
    moves whole to the next line and is cut only where it is longer than one; UAX #14 allows one.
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
  - The focused element that Enter presses, one with click listeners and no key context of its own,
    is in the key context `PRESSED_BY_ENTER` (`Interactivity::paint_mouse_listeners`), but for a
    field, a check box, a radio button, and a switch, whose Enter is their form's. A binding is
    matched before any element hears the key, so 0.3.0 leaves an Enter bound around a button no way
    to give way to it.
  - `StatefulInteractiveElement::aria_sort` (and `SortDirection`, re-exported) says which way a
    column heading sorts its table, written into the node as AccessKit's sort direction and into the
    debug tree as `sort`. 0.3.0 has no way to set it, so a sorted table reads as unsorted.
  - `StatefulInteractiveElement::aria_active_descendant_of` names an element the active descendant
    of the field whose focus handle it is given, as `aria-activedescendant` on that field does: the
    frame claims it while painting, and once the frame is written (`settle_descendant_claims`) the
    field's node names it. So a completion list beside the message box, rather than inside it, tells
    a screen reader which row is chosen while focus stays in the box. 0.3.0's
    `aria_active_descendant` names one only inside the focused element, and reports either as the
    focus itself; here the node with the focus keeps it and names its descendant, as a page must for
    the keyboard to stay where it is, and AccessKit's other adapters follow the name to it.
  - A string an element draws is a node of the tree, a label where it stands (`Window::say_text`),
    unless what it is drawn in says it: a control with a name of its own, a container with that very
    name, or one hidden from assistive technology (`A11yNodeBuilder::says`). 0.3.0 makes a node only
    of text given an id, so a sentence drawn as a div's child is heard by nobody. `Window::say_part`
    does the same for an element that draws words and controls as one text, as a message's line with
    a link in it is, and `Window::unsaid` keeps a text's own words out where what draws it says them
    otherwise, as that line does of a concealed spoiler.
  - The tree is built and its actions answered on `wasm32` as on the native platforms, for
    `gpui_platform_web`; 0.3.0 leaves both out there.
  - `StatefulInteractiveElement::aria_busy` marks an element busy, as `aria-busy` does, written into
    the node as AccessKit's busy flag and into the debug tree as `busy`, so a region standing in
    skeletons says it waits. 0.3.0 has no way to set it.
  - `StatefulInteractiveElement::aria_hidden` hides an element and everything in it from assistive
    technology, as `aria-hidden` does: the element makes a node of its own (a group where it has no
    role) marked hidden, which AccessKit's adapters leave out with its subtree, so the desktop app's
    title bar, whose words the window's title already says, is drawn but not read. 0.3.0 has no way
    to set it.
  - `Window::attach_a11y_adapter` (with `test-support`) hands a headless window's accessibility tree
    to an adapter, as a platform window hands its own, so the client's `a11y` driver reads it back
    through AT-SPI.
  - `contained` draws an element so that a panic in its `render`, layout, prepaint, or paint, in a
    size measured for it, or in what it defers takes nothing else of the window down: the window's
    stacks are lowered to where they stood, what was prepainted is taken back, another element
    stands in its place, and the caller is told (`src/window/contain.rs`). With it, an entity, a
    window, or a global whose update panics is given back, the layout engine too, and
    `App::update`'s count of pending updates lowered. 0.3.0 loses each of them to a panic that is
    caught, and carries out no effect afterwards. `Window::attempt` does the same for what is built
    on the way rather than drawn as an element. What the window draws by itself, the picture of a
    drag and a tooltip, is contained too: the drag is let go of, and the tooltip is not drawn.
  - `List::unseen_items` tells assistive technology of the items a list has not laid out, each by a
    node its caller makes (`UnseenItem`: a node and the nodes within it), in order around those it
    has, with no height, along the edge of the list they lie past; a request to focus or scroll to
    one is given back to the caller with its index. 0.3.0's tree holds only the items laid out, so a
    screen reader finds the list ending at the edge of the view.
  - `Window::transact` takes back the accessibility nodes written by a layout it gives up
    (`A11y::checkpoint`, `A11y::restore`), as it takes back hitboxes and the rest. 0.3.0 leaves
    them, so a list that lays its items out twice in a frame writes each item's node twice.
  - `HeadlessAppContext::shown_system_notifications`, `delivered_system_notifications`, and
    `simulate_system_notification_response` read the system notifications an app has shown and those
    still showing, and answer one as a click would, as `TestAppContext` already can, so the client's
    `notify` and `dm_calls` drivers check what they post, and take back, without a notification
    service. 0.3.0's `HeadlessAppContext` keeps no handle on its test platform.
  - `App::on_should_quit` answers the system asking the app to quit (macOS's Quit from the Dock,
    logging out, shutting down; never the app's own `App::quit`): at once, or held until the app
    quits or stays (`App::cancel_quit`), through `Platform::on_should_quit` and
    `Platform::cancel_quit`, which `gpui_platform_macos` below implements and other platforms leave
    as their default, never asking. The test platform keeps the answer, and `TestAppContext` and
    `HeadlessAppContext` ask it as the system would (`simulate_quit_request`) and say whether the
    quit is held (`quit_is_held`) and how many times the app quit (`quit_count`). 0.3.0 has no way
    to keep the system from quitting the app, so the client's sending guard asks only when the app
    menu's Quit is chosen.
  - `Pointers` says which kinds of pointer are attached, a fine one (a mouse, a touchpad, a pen) and
    a coarse one (a touchscreen), and `App::pointers` and `App::on_pointers_change` read them and
    hear each change, through `Platform::pointers` and `Platform::on_pointers_change`, which
    `gpui_platform_linux` and `gpui_platform_android` below implement; other platforms answer
    `None`, and the client asks their systems itself. The test platform says a mouse alone until
    `HeadlessAppContext::set_pointers` says otherwise, telling the app of the change as a device
    plugged in or taken away would. 0.3.0 says nothing of the pointers attached, so the client could
    only tell a phone by the platform it was built for.
  - `TouchIds` gives each touch a `TouchId` of its own, which `TouchId` asks a platform never to
    reuse, on a platform that names touches by ids it hands out again once a touch ends:
    `gpui_platform_android`, `gpui_platform_linux`, and `gpui_platform_web` below each keep one.
    0.3.0 has no such map, so each platform would keep its own.
  - The test platform's window answers `get_title` with the title last set, so a driver reads the
    window's title (`Window::window_title`) as it reads a platform window's. 0.3.0 answers an empty
    title.
  - `HeadlessAppContext::opened_url` and `opened_path` answer the page the app last opened in the
    system browser and the file it last opened with the system's application for it, as the test
    platform records them, so a driver sees where a link or a button led. 0.3.0 keeps the records on
    a platform the headless context does not hand out.
  - `HeadlessAppContext::simulate_window_decorations_change` answers a window's request for
    decorations as a desktop would (the other kind, or none drawn), and `simulate_window_resize`
    resizes a window, as `TestAppContext` already can, and the test platform's window counts the
    moves it is asked to start (`HeadlessAppContext::window_moves_started`), where 0.3.0's panics,
    so the client's `shell` driver draws the title bar headless and checks that a press on a menu
    over it starts no move.
  - `HeadlessAppContext::did_prompt_for_paths` and `simulate_path_prompt_response` say whether the
    app is waiting on the system's file picker and answer it as the reader choosing files would, so
    the client's `editor` driver adds a custom emoji from a picture on disk and its `fonts` driver a
    font from a file. 0.3.0 has both on the test platform alone, which the headless context does not
    hand out.
  - A window can be hidden and shown again, keeping everything in it (`Window::set_shown`,
    `Window::is_shown`, through `PlatformWindow::set_shown`, which answers whether the platform can
    and which `gpui_platform_linux` below implements), so the desktop app keeps running in the tray
    with its window closed. A hidden window's visibility is `Hidden`, and a window opened with
    `WindowOptions::show` false starts hidden where the platform can hide it. The test platform's
    window hides and shows as a desktop's does, and `HeadlessAppContext` opens its windows shown, as
    the windows the client's drivers stand for are. 0.3.0 can only close a window, which ends
    everything drawn in it.
  - A window zooms as a browser zooms a page (`Window::set_zoom`, `Window::zoom`): it draws at its
    display's scale times the zoom, so its viewport is that many times fewer pixels across and its
    layout reflows. What the platform measures (input events, the content size, the pointer, insets,
    the visible viewport, and the points and bounds its input handler is asked about) is divided
    into the window's units on its way in, and what the window hands the platform in its own units
    (the IME's position, the client inset and corner radii, the window menu's and the traffic
    lights' positions, the input region, the exclusive zone) is multiplied on its way out. The
    window's own geometry (`bounds`, `resize`, `WindowOptions::window_bounds`) stays in the
    platform's units. 0.3.0 has no zoom: `rem_size` scales what is sized in rems and nothing else.
  - Every animation runs at the reader's animation speed (`App::motion_scale`,
    `App::set_motion_scale`): each `Animation`'s duration and each spring's clock are stretched by
    the scale wherever the animation was written, so the client's own motion and gpui-kit's follow
    one setting. 0.3.0 runs each animation for the duration written into it; its only switch is
    `reduce_motion`, which stops them all.
  - `Window::with_element_opacity` is public, so an element fades what it holds while moving it in
    place (`with_element_offset`, already public), as the client's motion does, without a styled
    container of its own. 0.3.0 keeps it to the crate's own elements.
  - What an element paints can be drawn scaled about a point (`Window::with_element_scale`), as
    CSS's `transform: scale()` draws it: every quad, border, corner, shadow, path, underline, glyph,
    and picture, and every content mask set within, while layout, hitboxes, and the accessibility
    tree keep the element's own bounds. Glyphs and pictures are stretched from the size they were
    rasterized at, as a browser's compositor stretches a layer while a transform animates, so the
    atlas gains no entry per frame of an animation. The client's motion pops and grows elements with
    it. 0.3.0 has no transform of an element beyond an SVG's own.
  - A text system can be given faces it reads only when text needs them (`LazyFont`,
    `TextSystem::add_lazy_fonts`), each a member of a family under a name of the caller's, for the
    characters of its ranges, with a load that reads its bytes and a size adjustment, as a CSS
    `@font-face` rule with `unicode-range` and `size-adjust` gives a browser one. The bytes
    (`FontBytes`) may be shared, so one face standing in two families is held once. A load may
    answer that its bytes are on their way (`Poll::Pending`), as a browser's fetch is; the
    application calls `TextSystem::lazy_fonts_arrived` once any are here, which has every line laid
    out again. A platform text system that does not read faces so answers false, and the platform's
    own faces are used as before. 0.3.0 loads every face it is given at once.
  - `ShapedGlyphs::ids_mut` lets a platform's text system draw another of a font's glyphs in a
    glyph's place, as the web's blanks what waits for a face on its way.
  - `Window::debug_a11y_tree_json` says where each node is (`bounds`, in physical pixels), so the
    web build's driver finds a control drawn on the canvas, which controls are `disabled`, so a
    driver or a test does not take one for a control that works, and what is `modal`, and lists the
    frame's stops of Tab that have no node (`unexposed_tab_stops`, each by its element id), which
    the client's `a11y` driver fails on: Tab comes to one and a screen reader, finding nothing
    focused, says only the window. A debug build panics on one as it prepaints it instead
    (`A11y::note_unexposed_stop`, naming the element and where it was made), as on a focused node
    never made focusable, whether or not the stop has focus. 0.3.0's JSON leaves all four out, and
    only logs a focused element that has no node.
  - How far a box scrolls (`Interactivity::clamp_scroll_position`, the `ScrollHandle`'s
    `max_offset`) counts its border out of the room its content may take, so a bordered box scrolls
    its content's far end to its padding's, as a browser scrolls a `pre` to its end. 0.3.0 counts
    the border in, so a bordered box stops the border's width short of the content's end.
  - `HeadlessAppContext::turn` runs one turn of a platform's loop on the main thread and says how
    long its tasks, its input, and its frame each held the thread (`Turn`), with windows drawn only
    when a frame is asked of them (`HeadlessAppContext::draw_on_frames`), so the client's `budget`
    driver measures how long input waits. 0.3.0's headless context draws a window as soon as
    anything in it changes and runs tasks until none is left.
  - `HeadlessAppContext::read_accessibility` has each window opened from then on, by the context or
    by the app, read by assistive technology from the start (the test platform's
    `reads_accessibility`), so it writes its tree every frame and the checks that writing makes, the
    panic on a stop of Tab with no node among them, hold over every screen the client's drivers
    draw. 0.3.0's headless windows write no tree until a test activates each one.

  - `LiveImage` (`src/live_image.rs`, the web build's alone) is a picture read from a page's
    `<video>`: `surface` draws it fitted, clipped, rounded, faded, covered, and, where asked,
    mirrored as any picture is (`Window::paint_live_image`), through the part of `paint_image` that
    paints a tile, which both share. A new frame neither lays out nor paints: the window presents
    the scene last drawn again, and the renderer copies the frame as it does. Several videos' frames
    that come between two of the window's are one present. Only a frame of another size asks for a
    paint. In a window GPUI draws less often (one without focus) videos keep their pace over the
    scene last drawn. 0.3.0 has `paint_surface`, which Metal alone draws, and an `img` whose every
    frame is another image in the atlas.
  - `NativeView`, which 0.3.0 shows on macOS alone, says what a browser's platform needs to show one
    (`gpui_platform_web` below): what is in front of each view that takes the mouse, before each
    frame is drawn (`NativeViewCovers`, `PlatformWindow::set_native_view_covers`), since a browser
    decides where the pointer goes before the window is asked. `NativeView::set_corner_radii` rounds
    the hole a view shows through, and `NativeView::surface` is the view without the element that
    tracks its focus, for an element of the caller's that does. On the web the view lets scrolling
    through to what is behind it, since the window hears only the scrolling the page left.
  - `HitboxBehavior::BlockMouseExceptSecondaryPress`, which `occlude_except_secondary_press` gives
    an element, blocks the mouse as `BlockMouse` does but for a press of the right button without
    Shift, which what is behind it hears (`Frame::hit_test_for`). 0.3.0 can let only scrolling by.
  - `App::hide_cursor_until_mouse_moves` hides the pointer until it moves, as 0.3.0 does only for a
    key typed.
  - Under forced colours (`App::set_forced_highlight`, which the client sets while the system draws
    in a few colours of its own), every element outlines in the highlight what its fill no longer
    shows: that it is selected or a button pressed, within its bounds, and that it has the
    keyboard's focus, around them. Blurred shadows are not drawn. `Window::painted_shadows` gives a
    test the shadows drawn. 0.3.0 knows nothing of forced colours.
  - An emoji in a run of no colour is not drawn (`paint_line` in `src/text_system/line.rs`), as the
    run's other glyphs are not seen, so a hidden spoiler hides its emoji too;
    `Window::painted_pictures` gives a test the emoji and pictures drawn. Upstream draws an emoji in
    its own colours whatever its run's is.
  - A control answers a finger around it, however small it is drawn (`src/window/touch_area.rs`):
    where `Window::set_touch_area` gives a size, an element with a click listener, or marked
    `touch_control`, is pressed anywhere in a square that large about its middle, the nearer of two
    whose squares meet, and never where another small control is drawn. `not_by_touch` has a finger
    pass an element by, and `Window::control_at` says what a press at a place reaches. 0.3.0 presses
    a control only where it is drawn.
  - A finger's pan begins where its slop ended, so what it drags does not jump by the slop, and one
    that stops something coasting waits out the slop too, so a stop moves nothing. 0.3.0 scrolls by
    the slop at once.
  - An element may take a touch: raw `TouchEvent`s go to `Window::on_mouse_event`'s listeners, and
    `prevent_default` there, or on a pan's first scroll, ends what was being recognized of it, and a
    finger that joins it before it lifts taps and scrolls nothing. 0.3.0 keeps raw touches to its
    recognizer. `Window::touch_time` is when the touch being heard happened, which
    `PlatformWindow::input_delay` tells, and the recognizer goes by it; 0.3.0 goes by when it hears,
    so a throw behind a slow frame has the wrong speed. Both go by the executor's clock, which a
    test advances, and `VisualTestContext::simulate_input_delay` has what a test sends be heard
    late. `Window::scroll_time` is the same of the scroll being heard, so what tells one gesture of
    a wheel from the next by its rest between them is not fooled by a slow frame.
    `VisualTestContext::simulate_insets` has the system cover a window's edges.
  - A finger scrolls a box along the axis it moves on alone, where 0.3.0 turns a vertical pan
    sideways over a box that scrolls only sideways, as it turns a wheel.
  - `InteractiveText` is pressed by a tap. 0.3.0 listens for the release only once it has drawn the
    press, and a tap presses and lets go at once, so every other tap on a link does nothing.
  - `Window::is_text_input_focused` says whether what has the focus takes text, and so a touch
    screen's keyboard, which what puts that keyboard away asks first.
  - A finger held on an element picks up what `on_drag` gives it, where the element says so
    (`drag_on_long_press`), and carries and drops it by the mouse's own events; carried near the top
    or bottom of a box that scrolls, it scrolls the box. `Window::is_long_press_dragging` says that
    a finger carries the drag. In 0.3.0 only the mouse begins one.
  - `Window::stop_touch_momentum` stops what a finger's pan goes on scrolling after it has lifted,
    for a listener that took the pan for itself, as a bottom sheet pulled down does: the rest of a
    throw otherwise scrolls whatever is then where the pan began.
  - What the keyboard reaches is brought into view (`src/reveal.rs`): `FocusHandle::reveal`
    dispatches `RevealFocus` from the focused element, whose bounds any element that tracks a focus
    handle gives, and every `div` scrolling by its overflow answers it, inside out, moving the least
    that shows it. A `List` does not, since it keeps its place by its items. Assistive technology's
    Focus action asks it too. `Window::on_reveal` and `Window::aim_reveal_at` let an element of
    another kind take part, `Interactivity::revealed_by_frame` leaves an element to the frame drawn
    around it, and `Window::reveal_as_drawn` brings something that appears into view without the
    focus. 0.3.0 scrolls nothing as the focus moves; gpui-base does, among its own controls and
    scrollers (below).
  - A key goes to what assistive technology asked for Focus on before it was pressed:
    `Window::dispatch_event` carries out the requests waiting before it. In 0.3.0 they wait for a
    task's turn, which keys do not, so on a busy thread a key goes to what had the focus until then.
  - `InteractiveElement::tab_stops_while_focused` holds back the Tab stops within an element but
    while focus is on the handle it is given or among them (`TabStopMap::begin_hold`), as the
    controls of a list's row are where the arrow keys move between rows; `ListState::keep_drawn` has
    the item given that focus handle drawn though it is out of view, as the item focus is in is, so
    Tab reaches a list's one stop wherever it is. In 0.3.0 whatever is drawn is a stop, and nothing
    else is.
  - While focus-lost listeners are told, `Window::focus_lost_from` says whether what had it is a
    handle or was within it, and `Window::focus_lost_with_its_element` whether it went because it is
    no longer drawn rather than by `Window::blur`.
  - A tooltip goes once something drawn in front of its element takes the pointer, as the scrim of a
    dialog the element's press opened does, and one waiting to show is not shown then: the check
    made as the window draws hit tests the element's hitbox of that frame
    (`Window::pointer_reaches`). A press also cancels a tooltip waiting to show, until the pointer
    moves again. 0.3.0 checks only the element's bounds, so a tooltip stays drawn over a dialog
    until the pointer leaves them, and one pressed for shows once its delay is up.

  `client/gpui/app/tests/text` holds the line layout above against HarfBuzz, ICU4X, and UAX #9 over
  `spec/text/corpus.json`.

  Its manifest is the published one with a `[workspace]` table added and the `[[example]]` targets,
  whose sources are not imported, removed, each marked.

- **Upstream's own fix:** both of upstream's are on GPUI's `main`, unreleased; Aspen's own are not
  upstream. Drop this fork when the client moves to a GPUI release that has them and no other change
  here is left; `gpui_renderer_wgpu` and `gpui_platform_android` move with it.

### Running its tests

Upstream's unit tests (`src/`), these among them, read fonts and test helpers from elsewhere in the
GPUI repository and do not compile here. Run them with the fork's sources laid over a checkout of
GPUI at `v0.3.0`, whose manifest is given the two dependencies the fork adds for its line layout.
The files are copied without their times, which can be older than the checkout's last build, and
cargo would then not build them again:

```sh
rsync -rlD --checksum client/gpui/forks/gpui/src/ <gpui>/crates/gpui/src/
sed -i '/^\[dependencies\]/a icu_properties = { version = "2", default-features = false, features = ["compiled_data", "unicode_bidi"] }\nunicode-bidi = { version = "0.3", default-features = false, features = ["std"] }' \
  <gpui>/crates/gpui/Cargo.toml
(cd <gpui> && cargo test -p gpui --features test-support --lib -- \
  test_external_file_drop_after_key_down key_down_does_not_cancel_mouse_click test_aspen_ a11y \
  finger touch long_press reveal tooltip)
```

## `gpui_renderer_wgpu`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui),
  `crates/gpui_renderer_wgpu`, version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit
  `531fd5df`). Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui_renderer_wgpu 0.3.0 to fork".
- **What differs:** its cosmic-text text system, which Linux, Android, and the web build shape and
  draw with and macOS and iOS shape with (under `gpui_platform_apple` below), draws a font with a
  `wght` axis at the weight asked for. Upstream 0.3.0 loads each face once, shapes it at the face's
  own weight and rasterizes it with no variation coordinates, so every weight of a variable font
  draws as its default instance: Inclusive Sans's semibold and bold draw at 400, and Intel One Mono,
  whose default is 300, draws everything light. The fork:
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
  a `[workspace]` table, a `[patch.crates-io]` naming the `gpui`, `cosmic-text`, and `harfrust`
  forks by path for its own tests, and a `[[test]]` added, all marked.

  For GPUI's cluster layout (under `gpui` above), it hands GPUI each glyph's pen position and
  advance as cosmic-text laid it out (`GlyphMetrics`), and sets its font system to shape each line
  whole (`set_lays_out_unwrapped`, under `cosmic-text` below). `CosmicTextSystem::face_source` gives
  the bytes, index, family, weight, and size adjustment a `FontId` is drawn from, which the client's
  text checks shape again with HarfBuzz to compare and `gpui_platform_apple` hands to Core Text to
  draw the same face.

  It chooses the face of a font's fallback chain that draws a grapheme as cosmic-text's shaping does
  (`pick_covering_slot`, through `cosmic_text::face_draws`): the first face that has all of the
  grapheme, and a colour face where it asks for an emoji (variation selector 16) or one that is not
  where it asks for text (variation selector 15), leaving a grapheme no face of the chain draws so
  to the system's faces. Upstream chooses by the grapheme's first character alone, and sends every
  grapheme starting with an ASCII character to the primary face, so a keycap (`1️⃣`) was drawn from
  FreeMono's outline keycap, `©️` as text, and `☺︎` as an emoji. A space the primary face has no
  glyph of its own for, but which shaping draws from its U+0020 (a thin or narrow no-break space),
  is drawn by the primary face as Chromium draws it, rather than taken from the first face whose
  character map has it: Noto Sans Mongolian draws a narrow no-break space outside Mongolian as a
  dotted box. A narrow no-break space after text of a face that has one stays in that face, since
  Mongolian shapes the suffix after it with the word before it.

  A line's ascent and descent, which place its baseline in its line height, are those of the fonts
  its runs ask for (`asked_extent`), as CSS places a line's baseline by its first available font.
  Upstream takes the largest of every face that draws part of the line, so a line in Mongolian,
  Tibetan, Javanese, Korean, or another script drawn from a fallback face with its own metrics sat
  up to four points above or below where Chromium draws it, and moved when such a face appeared in
  it.

  It reads the lazy faces the `gpui` fork's `add_lazy_fonts` gives it (`LazyFonts`) as a browser
  reads `@font-face` rules with `unicode-range`: before a line is shaped, each grapheme its primary
  face does not draw reads, family by family down its fallback chain, the members whose ranges hold
  its characters, the last given first as CSS tries a family's rules, until one has the character
  (`read_lazy_faces`), and the chains are resolved again with the members read (`rebuild_chains`). A
  face that cannot be read is logged with its family and never asked again; one whose bytes are on
  their way is asked for again by each line that needs it, no family after its own being read
  meanwhile, and `CosmicTextSystem::is_waiting_for` says whether a character waits for one. Each
  member read is named by a name of its own before its family's, so a chain names the very slice
  that draws a grapheme and shaping takes no other; a member draws only the characters its ranges
  hold (`LoadedFont::ranges`), and the space a mark stands on, whatever else its file has;
  `face_source` and the font list name it by its family, and leave the members out of the fonts a
  reader may choose. A member drawn larger than the text around it (`LazyFont::size_adjust`, the
  emoji face's 1.2) is shaped and rasterized at that size, and leaves the line's ascent and descent
  as they are. Runs of one font that GPUI splits where only the colour changes, as a selection does,
  are shaped as one, since the face a grapheme falls back to depends on the grapheme before it in
  its run.

  Upstream's unit test `index_for_position_past_line_width` is ignored, with the reason: it looks
  for a trailing zero-width space drawn past the line's width, which GPUI's cluster layout does not
  draw.

- **The app's families hide the system's:** a family `add_fonts` adds hides every face of the
  system's of the same name, as an `@font-face` rule hides a browser's, so Aspen's text and code
  faces are drawn from the release it ships wherever a system has another release of Inclusive Sans
  or Intel One Mono installed (Arch's `ttf-intel-one-mono` holds static faces without the Greek ones
  the bundled release draws). Upstream adds the app's faces beside the system's, and a family name
  resolves to whichever of them it found first. `add_fonts_as` adds faces under a family of the
  caller's (a reader's own font, under an alias), left out of cosmic-text's own fallback as a lazy
  face's slices are, so they draw only text that names them.

- **Its text system without the renderer:** the renderer (wgpu, its atlas, and the web's canvas
  bindings) is a default feature, `renderer`, so `gpui_platform_apple`, which draws with Metal,
  takes the text system alone (`default-features = false, features = ["font-kit"]`) and builds no
  wgpu. Upstream has no such feature: every build of the crate builds wgpu. CI lints the crate so
  (`cargo clippy --no-default-features --features font-kit`), as no job builds for macOS or iOS.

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

- **Live images** (`src/live_images.rs`, the web build's alone) holds a texture for each
  `gpui::LiveImage`, drawn by the pipeline that draws every picture. Before a frame is drawn, the
  newest frame of each image the scene shows is copied into its texture by the browser; none is
  copied for an image no scene shows. WebGPU copies by `Queue::copy_external_image_to_texture`. On
  WebGL the texture is made beside wgpu and handed to it, so that `texImage2D` can fill it: wgpu's
  own textures take only `texSubImage2D`, for which Chromium draws each frame in main memory, about
  7 ms of the page's thread for 720p where `texImage2D` takes 0.1 ms. A texture goes with its
  image's last clone, when the video's size changes, and with every other when the WebGL context or
  the WebGPU device is lost. The atlas also tells whether the GPU has done the last frame that draws
  one (`PlatformAtlas::live_images_caught_up`), and until it has, the window presents no other for a
  video alone, so what the user does waits for one frame at most rather than for every frame queued.

- **Native views:** where the scene shows one (`gpui::PaintNativeView`), what was drawn before it is
  erased (`vs_native_view`, `fs_native_view`), as far as its rounded corners and what clips it
  reach, so the element under a page's canvas shows through and what is drawn after covers it and
  blends with it. Upstream's renderer draws nothing for one. Subpixel text, which is blended by
  channel, writes how much it covers to the alpha channel, so text drawn over a view stays. On
  WebGPU the surface is blended with the page only while a view shows
  (`WgpuRenderer::show_beneath`), and opaque otherwise; a WebGL canvas is always blended.

- **Vulkan before GL:** a native window's context is made on an instance with Vulkan alone, refusing
  software adapters, and only when that gives none that configures the surface on one with Vulkan
  and GL, as upstream makes it (`create_context_and_surface`; `WgpuContext::instance` takes the
  backends). wgpu's GL backend opens EGL as its instance is made, which loads every vendor glvnd
  lists, so upstream's instance maps Mesa's libgallium and libLLVM and NVIDIA's EGL libraries, up to
  100 MB resident, on a machine drawing with NVIDIA's Vulkan driver. The headless context tests and
  benchmarks use keeps both backends.

- **Upstream's own fix:** GPUI's `main` draws variable fonts at the requested weight since
  zed-industries/gpui#313 and #359 (with fallback faces following the weight, which this fork does
  not do). It does not draw COLRv1 paint graphs: since zed-industries/gpui#417 it draws such a
  glyph's outline in the text colour, and zed-industries/gpui#86, open, asks for colour. Drop this
  fork when the client moves to a GPUI release that has the weights, draws COLRv1 in colour, and
  makes no GL instance where Vulkan draws; run `tests/colr.rs` against it first.

### Running its tests

Aspen's tests of the changes are `tests/variable_weight.rs`, `tests/lazy_faces.rs`, and
`tests/app_faces.rs`, which read the client's bundled fonts, and `tests/colr.rs`. The fork is a
workspace of its own, so they run from its directory, against the versions the client builds:

```sh
cd client/gpui/forks/gpui_renderer_wgpu
cp ../../Cargo.lock .   # not ignored: remove it afterwards
cargo test --test variable_weight --test colr --test lazy_faces --test app_faces
rm Cargo.lock
```

Upstream's unit tests (`src/`), Aspen's among them, read fixture fonts from the GPUI repository and
do not compile here. Run them in a checkout of GPUI at `v0.3.0` with the `gpui` and
`gpui_renderer_wgpu` forks' sources laid over its crates, the dependencies they add named in its
manifests, the `cosmic-text` and `harfrust` forks patched in, and `client/gpui/fonts` linked at its
root as `fonts`, so Aspen's tests find their fonts there too:

```sh
forks="$PWD/client/gpui/forks"
rm -r <gpui>/crates/gpui/src && cp -r "$forks/gpui/src" <gpui>/crates/gpui/
cp -r "$forks"/gpui_renderer_wgpu/{src,tests} <gpui>/crates/gpui_renderer_wgpu/
# The fork's renderer is behind a default feature upstream's manifest lacks; its dependencies are
# not optional there, so the feature only needs to be named.
sed -i 's/^default = \[\]$/default = ["renderer"]\nrenderer = []/' <gpui>/crates/gpui_renderer_wgpu/Cargo.toml
ln -s "$PWD/client/gpui/fonts" <gpui>/fonts
(cd <gpui> && cargo add -p gpui icu_properties@2 --no-default-features -F compiled_data,unicode_bidi)
(cd <gpui> && cargo add -p gpui unicode-bidi@0.3)
(cd <gpui> && cargo add -p gpui_renderer_wgpu tiny-skia@0.12 --no-default-features -F std,simd)
printf '[patch.crates-io]\ncosmic-text = { path = "%s" }\nharfrust = { path = "%s" }\n' \
  "$forks/cosmic-text" "$forks/harfrust" >> <gpui>/Cargo.toml
(cd <gpui> && cargo test -p gpui_renderer_wgpu --all-features)
```

## `gpui_platform_apple`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui),
  `crates/gpui_platform_apple`, version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit
  `531fd5df`), the Metal renderer and Core Text text system GPUI's macOS and iOS platforms share.
  Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui_platform_apple 0.3.0 to fork": the published
  manifest, build script, sources, and licence, without cargo's `Cargo.toml.orig`,
  `.cargo_vcs_info.json`, and `Cargo.lock`.
- **What differs:** its text system (`src/text_system.rs`) shapes with HarfBuzz and draws with Core
  Text. `AppleTextSystem` keeps its name and its `font-kit` feature, which the unforked
  `gpui_platform_macos` and `gpui_platform_ios` build it by, and holds the `gpui_renderer_wgpu`
  fork's `CosmicTextSystem`, built without its renderer (under `gpui_renderer_wgpu` above). Every
  call of `PlatformTextSystem` goes to that text system, so macOS and iOS register fonts, read lazy
  faces, choose fallback faces, shape, measure, and lay out lines with the same code as Linux, but
  `glyph_raster_bounds` and `rasterize_glyph`, which draw the glyph id it chose with Core Text:
  - The face is made from the bytes the cosmic-text text system shaped (`face_source`), with
    `CTFontManagerCreateFontDescriptorFromData` over the same memory (`CFData` holding the `Arc`). A
    face of a collection is first written out as a font file of its own (`face_of_collection`), as
    Core Text names a collection's faces in an order of its own, which a variable collection's named
    instances make hard to map back to an index.
  - Every axis of a variable face is set (`kCTFontVariationAttribute`): `wght` at the weight the
    text system drew it at, every other axis at its default, as swash draws it; and Core Text's
    automatic optical size is off (`kCTFontOpticalSizeAttribute` `"none"`), as it otherwise sets
    `opsz` by the size drawn over the value given, which drew SF's marks wider than shaped.
  - It is drawn at the size the text system shaped it at, the font size times the face's size
    adjustment (`LazyFont::size_adjust`). Neither draws a synthetic bold or oblique: the cosmic-text
    text system draws a face as it is, and so does a Core Text font made from its bytes.
  - Drawing is upstream's: a grey context with Apple's antialiasing and subpixel positioning, the
    variant's subpixel offset, font smoothing for dilation on macOS, and a premultiplied colour
    context for an emoji. A glyph with no ink has empty bounds (upstream gives 2 by 2 pixels).
  - A face Core Text cannot read is logged and drawn by the cosmic-text text system's swash
    rasterizer (`Drawn::Shaper`); `AppleTextSystem::draws_with_core_text` says which, for the text
    checks.

  The cosmic-text text system finds the system's fonts through fontdb (`/System/Library/Fonts`,
  `/Library/Fonts`, the downloaded assets, `~/Library/Fonts`) and falls back through the faces
  cosmic-text names for Apple's systems (under `cosmic-text` below).

  Core Text paints COLRv1 (`tests/colr.rs`): fills, the three gradients, and composite modes, each
  within the bounds Core Text measures by what the glyph paints, so the client's emoji face, Noto
  Color Emoji as shipped (COLRv1), is drawn by Core Text on Apple's systems as swash and
  `src/colr.rs` draw it on Linux; the client's seam check (`client/gpui/app/tests/text/seam.rs`)
  compares the two glyph by glyph. A COLRv0 glyph over an empty base glyph is measured by that empty
  outline and given no bounds, so GPUI draws nothing of it; no face the client ships is COLRv0.

  Its manifest is the published one with a `[workspace]` table, a `[patch.crates-io]` naming the
  `gpui`, `gpui_renderer_wgpu`, `cosmic-text`, and `harfrust` forks by path for its own tests, the
  `gpui_renderer_wgpu` (the text system) and `ttf-parser` (a face's axes and a collection's faces)
  dependencies of its `font-kit` feature in place of `font-kit`, a `wuff` dev-dependency (the
  bundled emoji face is WOFF2), and `[[test]]`s added, all marked.

- **Upstream's own fix:** none: upstream shapes with Core Text. Drop this fork if GPUI's Apple
  platforms come to shape with HarfBuzz and draw by glyph id.

### Running its tests

Aspen's tests of the changes are `tests/variable_weight.rs` and `tests/colr.rs`, which read the
client's bundled fonts (the emoji face once `pnpm install` in `client/` has written it) and the
`gpui_renderer_wgpu` fork's COLR test font, and `src/text_system.rs`'s unit tests, which run with
upstream's (`--lib`, with `test-support`). They run on a Mac, from the fork's directory, against the
versions the client builds; `runtime_shaders` compiles the Metal shaders at run time, for a Mac
without Xcode's Metal Toolchain:

```sh
cd client/gpui/forks/gpui_platform_apple
cp ../../Cargo.lock .   # not ignored: remove it afterwards
cargo test --features font-kit,runtime_shaders --test variable_weight --test colr
cargo test --features font-kit,runtime_shaders,test-support --lib
rm Cargo.lock
```

## `cosmic-text`

- **Upstream:** [pop-os/cosmic-text](https://github.com/pop-os/cosmic-text), version 0.19.0 as
  published on crates.io. MIT OR Apache-2.0, `LICENSE-MIT` and `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import cosmic-text 0.19.0 to fork": the published
  manifest, sources, tests, test fonts, benches, sample texts, documents, and licences, without
  cargo's `Cargo.toml.orig` and `.cargo_vcs_info.json` or upstream's screenshots.
- **What differs:** `FontSystem::set_lays_out_unwrapped`, which the GPUI text system sets, shapes
  for a caller that wraps lines itself, as GPUI does:
  - each run of one direction is shaped whole (`ShapeSpan::build` makes the span one word, its
    spaces kept in it), where upstream shapes each UAX #14 word apart, so kerning and contextual
    forms never reach across a place a line may break (Japanese, Tibetan, and Latin kerning were
    lost);
  - each grapheme is drawn from the first face of the fallback order that has every character of it
    but the ones shaping hides (`shape_run_by_coverage`, with harfrust's `is_default_ignorable`), a
    space shaping draws from the face's own U+0020 (harfrust's `is_drawn_from_space`), and a tab,
    which cosmic-text shapes as a space, counted as had by a face with a space (`face_has`), as a
    browser draws a thin or narrow no-break space in the first face of its stack, and each run of
    graphemes in one face is shaped together. Upstream shapes the run in its first face and splices
    the clusters that face lacks in from another face's shaping of the whole run, which can split a
    cluster between two faces.

  A grapheme that asks for an emoji (variation selector 16) is drawn from the first colour face that
  has it, and one that asks for text (variation selector 15) from the first face that is not colour
  (`Presentation`, `face_draws`, `is_colour`), as Chromium draws them; where no face draws it so,
  the first face that has it. GPUI's text system chooses within a font's fallback chain by the same
  rule.

  And for every caller, `shape_fallback` hands the shaper the text around the run it shapes as
  context, which Arabic joining reads across a change of face, and shapes a run of only Common and
  Inherited characters (digits, punctuation, spaces) in the script of the text before it, or after
  it at the line's start (`run_script`), as UAX #24 resolves them and Chromium shapes them. Upstream
  lets the shaper guess the script from the run alone, so a number after Hebrew was shaped as Common
  and kerned, where HarfBuzz's Hebrew shaper applies no `GPOS` from a face without Hebrew in it and
  Chromium does not kern it. Its manifest has a `[workspace]` table and names the `harfrust` fork
  below by path, both marked.

  `FontSystem::exclude_from_fallback` keeps a face out of cosmic-text's own fallback (the script,
  common, and any-face fallbacks of `FontFallbackIter`), so it is drawn only where text names its
  family, as a browser draws from a web font only where a stylesheet names it. GPUI's text system
  excludes the lazy faces it reads, each of which draws only the characters of its ranges.

  Whether a face varies to the weight asked for is looked at once its family is the one wanted, and
  kept per face (`FontSystem::varies_to`). Upstream opens the file of every face installed to learn
  it (`FontMatchKey::variable_weight_match`) the first time text of each family, weight, and style
  is shaped, and again after any change to the font database: 130 to 250 ms in one frame with 2,400
  faces installed, each time a message brought a new style or script into view.

  iOS falls back through the faces cosmic-text names for macOS (`src/font/fallback/macos.rs`), the
  faces of Apple's systems, rather than the Linux faces of `unix.rs`, which upstream selects for
  every Unix but macOS.

  `layout_spans`, laying a line out from its beginning, lays out all of its first span when that
  span runs against the line's direction (`resumes`): upstream takes the first span's first glyph
  for a place to resume at, which for such a span is where it ends, so the digits opening a
  right-to-left line (`16/12/2026` before Arabic) were dropped from it.

- **Upstream's own fix:** none. Drop this fork if cosmic-text gains a way to shape lines unwrapped
  whole and by coverage, or if GPUI's text system moves off cosmic-text.

### Running its tests

Upstream's tests run with the change off, as upstream's callers have it; the client's text checks
(`client/gpui/app/tests/text`) hold the change against HarfBuzz. It is a workspace of its own:

```sh
cd client/gpui/forks/cosmic-text
cp ../../Cargo.lock .   # not ignored: remove it afterwards
cargo test
rm Cargo.lock
```

## `harfrust`

- **Upstream:** [harfbuzz/harfrust](https://github.com/harfbuzz/harfrust), version 0.5.2 as
  published on crates.io, the version cosmic-text 0.19.0 shapes with. MIT, `LICENSE`, which the
  published crate does not carry, so it is the repository's, as 0.15.0 publishes it.
- **Imported in:** the commit "GPUI client: import harfrust 0.5.2 to fork": the published manifest,
  README, and sources, without cargo's `Cargo.toml.orig`, `.cargo_vcs_info.json`, and `Cargo.lock`.
- **What differs:**
  - `SequenceContextFormat3::would_apply` (`src/hb/ot/contextual.rs`) matches the sequence against
    all of its coverages, the first glyph's among them, as HarfBuzz does. 0.5.2 matches it against
    one more glyph than there are coverages, so it never matches; the Indic shapers ask it whether a
    consonant has a below-base form when finding a syllable's base, and Noto Sans Bengali forms
    ra-phala with a format 3 lookup, so every প্র and দ্র was drawn as a visible virama and a whole
    র.
  - `is_default_ignorable`, the characters shaping hides, and `is_drawn_from_space`, the spaces it
    draws from a font's U+0020 where the font has no glyph of their own, made public for the
    `cosmic-text` fork, which then need not keep lists of its own.

  Its manifest has a `[workspace]` table, marked.

- **Upstream's own fix:** harfrust 0.14.0 matches format 3 as HarfBuzz does, behind a new API that
  cosmic-text 0.19.0 does not use; usvg's harfrust 0.12, for text in SVG pictures, still has the
  bug. Drop this fork when the client's cosmic-text shapes with harfrust 0.14 or later.

### Running its tests

The published crate's unit tests run here; upstream's shaping tests are not published. The client's
shaping check (`client/gpui/app/tests/text`, the `bengali` case) holds the fix. It is a workspace of
its own:

```sh
cd client/gpui/forks/harfrust
cp ../../Cargo.lock .   # not ignored: remove it afterwards
cargo test
rm Cargo.lock
```

## `gpui-base`

- **Upstream:** [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit), `crates/gpui-base`,
  version 1.0.0 as published on crates.io, the engine under gpui-kit's inputs and selectable text.
  Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui-base 1.0.0 to fork": the published manifest,
  README, licence, sources, tests, and benches, without cargo's `Cargo.toml.orig` and
  `.cargo_vcs_info.json`.
- **What differs:** the input (`src/input/`) draws, reports, and moves through text in either
  direction as GPUI's cluster layout lays it out:
  - a selection is drawn as a box over each run of selected clusters in each row
    (`InputLine::selected_spans`, from `ShapedLine::selected_spans`), rows of one box each joined in
    one outline (`outlines`), and a selected newline's cell at the paragraph's end, the left of a
    right-to-left one. Upstream draws a row's selection from its start's caret to its end's, which
    in bidirectional text covers graphemes that are not selected and leaves out some that are;
  - selected text is drawn in the theme's `selection_foreground` where its glyphs lie on the
    selection (`InputLine::paint_selected`), as GPUI's `TextLayout::set_selected` draws it. Upstream
    keeps the text's own colours;
  - an input that grows with its text leaves the rounding of its measured height to layout, which
    rounds it up to a device pixel. Upstream rounds it up first as well, so at some fractional
    scales it is laid out a device pixel taller than its rows;
  - `selection_bounds_for_range`, which the platform asks for a selection's boxes, answers with
    those boxes, where upstream answers none;
  - the arrow keys follow the paragraph's direction (`arrows_mirrored`) in either layout direction,
    as Chromium moves a caret in a line whose direction is `auto`. Upstream mirrors them only when
    the app's layout direction is right to left, so in a left-to-right app Right moves backwards
    through a right-to-left paragraph's drawing;
  - a field's text takes the room its style's letter spacing gives it (`TextStyle::run_spacing`,
    from the `gpui` fork), and a field that wraps measures its lines with it
    (`TextWrapper::set_letter_spacing`): by shaping, rather than its lookups of each character's
    width, and in a line holding inline elements by the `gpui` fork's `LineWrapper` letter spacing,
    where the text system draws the spacing. The runs it shapes for other things (line numbers,
    invisibles, completions) take none (`RunSpacing::default()`).
    `text_wrapper::tests::letter_spacing_is_measured_as_drawn` holds it.

  And in the input's spelling (`src/input/base/spelling.rs`), which upstream checks only in an input
  given a checker, at once:
  - `set_default_spell_checker` gives every input one, as a browser checks every text field, but for
    a field marked `spell_check(false)`, a password (revealed or not), a code editor, and a field
    that cannot be edited;
  - a checker answers with what it knows and changes its `revision` when it knows more, so drawing
    never waits on it, and its `guesses` are a `Task`, which the context menu waits for;
  - the word being written is left unmarked as Chromium leaves it: the one the caret is in or at the
    end of since it was last typed at, and what an input method is composing. Upstream leaves
    unmarked any word the caret stands at the end of, a finished one gone back to included. A line
    of text is marked only while it is focused;
  - `open_context_menu_from_keyboard` opens the field's menu at the caret, and
    `context_menu_from_keyboard` tells its handler so;
  - an underlined word is a text run of its own, marked as a spelling error, so assistive technology
    can say so.

  And outside the input, in the window's text selection (`src/text_selection.rs`), which the
  client's messages take part in:
  - a run's selection is the text between the carets its two ends place, in logical order
    (`run_caret`, through GPUI's `TextLayout::closest_index_for_position`), as a browser selects;
    upstream takes the glyphs drawn between the ends' x, which in bidirectional text selects
    graphemes the drag never crossed;
  - `TextSelectionRegistration::in_paint_order` and `TextSelectionHandle::projected_copy_text` are
    public, so a participant of the client's own is ordered by where it is painted and redraws when
    what it adds to a copy changes, as the crate's own `SelectableText` does;
  - `TextSelectionRun::leaving_out` leaves some of a run's text out of every selection across it, as
    a page leaves out what is `user-select: none`: a copy goes without it, and
    `TextSelectionRun::selected` gives a participant the rest to draw selected. The client leaves
    out what a hidden spoiler hides. Upstream selects the whole of a run.
  - `TextSelectionRun::copying_as` copies some of a run's text as other text, as a page copies a
    picture as its `alt`, and `TextSelectionRun::copied` is what a copy of part of the run gives.
    The client copies a custom emoji as its name, and as nothing the marks that hold a name's
    direction apart from its line's. Upstream copies the run's own text.

  And in what a disabled control tells assistive technology: `A11yDisabledExt::a11y_disabled` takes
  back every action but focus (`src/a11y_disabled.rs`), since a control that only keeps a press from
  what is beneath it offers one like any other, and a text field's node says the field is disabled
  (`src/input/base/state.rs`), which upstream says on the frame around it, which has no node.

  And in what `Popover` says to a screen reader (`src/popover.rs`, `surface`): a popover's surface
  is a dialog named by `Popover::accessibility_label`, modal while it is open, since the page beside
  it is out of reach until it closes, and Tab and Shift+Tab go round what is in it (`focus_trap`),
  as a dialog's do; one marked `Popover::menu` takes no role, so the menu inside it is what a screen
  reader meets, and its keys are its own. Upstream's surface is always an unnamed dialog that is not
  modal, so a screen reader leaves it for a page that takes no press, Tab leaves it for the page
  behind it, and every menu is read as an unnamed dialog with a menu in it.

  And in what is beside an open popup: `shield` (`src/shield.rs`) is a layer over the window, drawn
  before every popup that a press outside closes, which keeps the press, the wheel, and the pointer
  from what is beneath, the popup's own trigger included, and lets only a right click by, to open
  the next menu. `Popup::shielded` draws it (so `Popover`, and `gpui-component`'s menus),
  `set_shield_top` leaves the title bar the application draws within reach, and
  `Dialog::passes_secondary_press` lets the right click past a dialog shown as a popover. A press
  outside a popover and one opened from it closes the one in front alone. Upstream's popovers let
  all of it through, so the press that closes one also presses what it lands on, and one press
  closes both; the test of that is changed, marked.

  And in what the platform's back gesture does (`src/back.rs`): `claims_back`, drawn first within
  something open over the page, claims the gesture while it is drawn and puts the thing away once it
  is committed, the one drawn last, in front, before any other. `Popover` and a modal `Sheet` claim
  it, and so does the topmost `Dialog`, which it closes as Escape does. `Dialog::close_on_back`
  (`gpui-component`'s `Dialog::closes_on_back`) says otherwise than Escape does; over a dialog it
  does not close, it does nothing, there or beneath. Upstream's claim nothing, so on Android back
  leaves the app with a dialog open. The app's `back::` tests hold it.

  And in what Enter does in a `Dialog`: it presses the button that has the focus (the `gpui` fork's
  `PRESSED_BY_ENTER`), as in a page, and confirms the dialog from anywhere else. Upstream's confirms
  it from a button too, so Enter on Cancel does what the dialog asks about. The app's `dialogs::`
  tests hold it.

  And in which menu a right click opens, which `gpui-component`'s context menu asks:
  - `GlobalState::claim_context_menu` and `take_context_menu_claim` let a control inside a context
    menu's trigger keep a right click for its own menu; the input claims the press it opens its cut,
    copy, and paste menu for. Every focusable element prevents the default of every press, so the
    default cannot say whether a control inside meant to keep it;
  - `TextSelection::selected_within` says whether text selected in the window lies within some
    bounds, so a right click over a selection is offered Copy, as a browser does.

  And in its motion: its transitions, presences, keyframes, sequences, and springs (`src/motion.rs`,
  `src/motion/`) run at the reader's animation speed, GPUI's `App::motion_scale` above. Its reading
  of the device's reduce-motion setting (`src/reduce_motion.rs`) is reported as the global
  `SystemReducedMotion` whether or not the application has taken `reduce_motion` over, so the client
  keeps fades on a device that reduces motion and stops only travel and growth, as the TypeScript
  client does; upstream reads the setting into `reduce_motion` alone, which stops every animation. A
  `Slider` says its value to assistive technology in words where the number would mislead
  (`Slider::accessibility_value_text`, AccessKit's value), as a slider over uneven steps must;
  upstream gives only the number, which reads out the position, and it takes a description, said
  after them (`Slider::accessibility_description`). A `Tabs` list whose panels show at once can
  select as the keys move (`Tabs::activates_on_focus`, the ARIA tabs pattern's automatic
  activation), a letter moves to the next tab whose name's first letter it is, and a tab can be
  given the focus it holds (`Tab::focus_handle`), so the application can move focus to it;
  upstream's list only moves focus, by the arrows, Home, and End. A press on a focusable `Slider`'s
  thumb focuses it, as one on its track does and as either focuses a browser's range input, so its
  keys move it next; upstream's thumb keeps the press from the slider, which stays unfocused. An
  element marked with `text_selection_scope` keeps its own accessibility node, role, and name (the
  marker passes `a11y_role` and `write_a11y_info` through), so a sheet's surface, marked directly,
  stays a dialog to assistive technology; upstream's marker drops them, which hides any element it
  marks that is not wrapped in another element first. Every popover, menu, select list, and tooltip
  arrives from the side it opened on, by one rule, as the TypeScript client's `[data-placement]`
  rule moves them (`src/arrival.rs`): while the application sets the global `PopupArrival`
  (duration, distance, curve), a `Positioner` given `arrives` draws its popup from that distance off
  its resolved side (or its anchor's, when anchored by a corner), fading in, at the reader's
  animation speed and at once where `reduce_motion` holds, restarting each time it is drawn after a
  frame without it. `Popup` (so `Popover`) and the tooltip overlay arrive so; a tooltip switched to
  from another moves as its renderer moves it, and arrives only when shown afresh. `Arriving` does
  the same for a popup GPUI's `anchored` places. And each leaves as the TypeScript client's
  `[data-exiting]` rule fades it: while the application sets the global `PopupDeparture` (duration,
  curve), a popup closed starts a `Departure`, which its owner keeps drawing it through
  (`Positioner::departs`, `Popup::departs`, or `Departing` for one `anchored` places), fading where
  it rested at the reader's animation speed, with a shield over it inserted after its content so
  nothing inside takes a press, until it has gone; at once where `reduce_motion` holds. A closed
  `Popover` draws its content so, and the tooltip overlay the tooltip it hid, until another shows.
  Upstream's popups appear in place and go the moment they close. `Popup::beside` (and
  `Popover::beside`) stands a popup beside its trigger, at its end with their tops level, turning to
  its start where there is no room; upstream hangs one only from its trigger's edge, by an anchor
  that never turns. No tooltip shows while the last input was a touch, in a browser too, where
  upstream has them for what was touched last. `TooltipOverlay::discard` and `ToastManager::remove`
  drop a tooltip and a toast at once, with no exit, which would draw them again: ones that failed to
  draw. `Dialog::stacked_at` (and `AlertDialog`'s) gives a dialog its place among those open, which
  it is drawn by; upstream draws a dialog by the index that names it, which gpui-component numbers
  over every dialog the window ever opened, so after some ninety a dialog is drawn over the popups
  opened from it. A popover's trigger and a text field answer a finger near them (the `gpui` fork's
  `touch_control`), and a `Positioner` keeps its popup out from under what the system draws over the
  window's edges, as a status bar; upstream keeps it within the window alone. A tooltip takes a
  press on what it draws, as an occluding popup does, but not on the room it keeps around it
  (`TooltipOverlay::content_room`, which `gpui-component` sets to its tooltip's margin) nor over its
  own trigger (`Positioner::occlude_beside_trigger`), so a press on one drawn over the app's title
  strip moves no window; upstream's tooltip takes no press, which falls through to whatever lies
  under it. The tooltip's bubble is `test_support`, found by its id in a driver. What a navigation
  key focuses is brought into view by the `gpui` fork's `RevealFocus` (above), whatever kind of
  element it is and whatever scrolls around it (`src/reveal_tab_focus.rs`); upstream's request is
  its own, which only its controls give their bounds to and only `ScrollBounce`, `VirtualList`, and
  a parent bound to a `Scrollbar` answer, so a focusable `div` is never brought into view and a
  `div` that scrolls never moves for one. A test's `ElementSnapshot::focused_itself` tells focus on
  the element from focus on something within it, and `ElementSnapshot::busy` reads whether it says
  it is busy.

  Its manifest has a `[workspace]` table and patches in the `gpui`, `gpui_renderer_wgpu`,
  `cosmic-text`, and `harfrust` forks, so its tests run on the text system the client builds, all
  marked. Two of its unit tests are changed to compile against the `gpui` fork and the published
  files, each marked: one builds a `WrappedLineLayout`, which has a field of the fork's own, from
  its default, and one reads the crate's README rather than the repository's.

- **Upstream's own fix:** none. Drop this fork if gpui-base draws and reports selections by cluster,
  moves its arrows by the paragraph, lets a popover be named or be a menu's, and lets a context menu
  tell a control's right click and a selection apart, and moves its popups in from the side they
  open on and out as they close, and keeps a press on a tooltip in it, or if the client moves off
  gpui-kit.

### Running its tests

The client's checks hold the changes: `composer::tests` (the message box's selection boxes and arrow
keys) and `selectable::tests` (a message's selection) in `aspen_gpui`, which lay text out with the
client's fonts, and the `a11y` example reads a menu's popover back as a screen reader does. The
crate's own unit tests run here, with their `test-support` feature; the input's, the popover's, the
tooltip's, and the popups' arrival's are the ones its changes touch, and the `motion` example checks
a menu arriving and leaving, and a popover leaving, in the app:

```sh
cd client/gpui/forks/gpui-base
cp ../../Cargo.lock .   # not ignored: remove it afterwards
cargo test --features test-support --lib -- input:: popover:: motion:: reduce_motion:: slider:: arrival:: tooltip:: a11y_disabled:: \
  shield:: tabs:: reveal_tab_focus:: text_selection::
rm Cargo.lock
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
  - It says which kinds of pointer are attached (`src/pointers.rs`, the `gpui` fork's
    `Platform::pointers`): `GpuiActivity` reads the input devices as it is created and on each
    change an `InputManager.InputDeviceListener` hears of, a touchscreen counting as coarse and a
    mouse or touchpad as fine, and hands them to the native side, which wakes the event loop to tell
    the app. Upstream says nothing of them.
  - Its touches (`src/touch.rs`) take their ids from the `gpui` fork's `TouchIds`, keyed by
    Android's pointer id, and a cancel ends every touch in flight, the ones it does not name too.
    Upstream numbers them itself and forgets a touch a cancel leaves out.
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
- **What differs:** it reads what Aspen's messages hold as `remark-parse` and `remark-gfm`
  (micromark-core-commonmark 2.0.4 and micromark-extension-gfm-autolink-literal) do, which is what
  `aspen_client_markup` needs to read a message as the TypeScript client does. Its vectors
  (`spec/markup/trees.json`) hold the two together. Each change in the sources is marked "Aspen
  fork".
  - `*` and `_` written against each other open and close as CommonMark's flanking rules say.
    Upstream's `construct::attention::get_sequences` lets either marker open whenever the other
    follows it and close whenever the other precedes it, so `x*_a_*y` nests two emphases where
    CommonMark and micromark read `x*`, an emphasis, and `*y`. The fork drops those two arms; `~`
    keeps its exception, as micromark gives it. Before a line's first character is the line ending,
    or nothing on the first line, not the quote's `>` that upstream finds there, so `>**` alone on a
    line closes nothing.
  - `to_mdast_with_parts` (`src/written_parts.rs`) gives the tree `to_mdast` does and, beside it,
    where the label, destination, title, and reference of each link, image, and definition were
    written, and each code span. The events hold these and the tree does not. `aspen_client_markup`
    reads the addresses in each part alone.
  - No literal address starts after a `[` or `![` with no `]` yet (`after_unbalanced`), so the words
    of ``[https://a.example/`b`](c)`` are an address and code, not one address.
  - An email address is found as the text is read (`begins_email`), as micromark finds it, where
    upstream looks for an `@` in what is left once it has read the rest: so `www.b@c.example` and
    `_b@c.example` are one, and `mailto:` and `xmpp:` before one are text. None starts right after a
    letter or digit of ASCII, `.`, `-`, `_`, `+`, or `/`, or in brackets with no end yet. The
    addresses that `mdast-util-gfm-autolink-literal` finds in the text of the tree afterwards are
    found by `aspen_client_markup` (`parsed_addresses`).
  - Punctuation after `https://` makes it no address (`begins_domain`), and the end of a table's
    cell ends one as white space does (`trail`).
  - What is before the first byte of a line is the line ending, whatever mark of a container the
    line starts with (`Tokenizer::move_to`), so `www.` starts an address right after a `>`.
  - Four texts upstream panics on, or nests wrongly, are read: a list item after one that ends in
    code with no closing fence (` - ``` ` and then `- b`, or `1. b`), as `list_item::resolve` finds
    where each item ends by the item's own events; a heading whose paragraph starts with an
    underline that has nothing over it (`heading_setext::start`); a space before a line's end in a
    link's title (`resolve_whitespace` leaves content still to be read alone); and a list item,
    quote, or footnote after a table that ends in what may begin HTML (`- <`). A construct that
    turns out not to be there only once its line has ended is read again from the line's start, and
    upstream then answers whether the line is lazy, or opens a container, for the line after it or
    for none. The fork keeps the answer for each line (`Tokenizer::lazy` and `Tokenizer::pierce`),
    as micromark does.
  - Text after a container's mark and a tab (`>` and a tab) leaves the tab out (`trim_data`), and
    what starts in the columns left of a tab is placed after it (`Point::to_unist`), as in
    micromark.
  - A tab is as many columns as it fills. A list item is as wide as its mark and the tab after it
    (`list_item::after`), so two spaces do not continue the item of `-`, a tab, and `a`; a code
    fence is indented by as much (`raw_flow`); and code that starts within a tab keeps the columns
    that are its own, as spaces (`on_exit_data`, `Slice::from_position`).
  - A new container ends the flow before it even where it is inside every open one
    (`document::container_new_after`), so `a` and then `1.     b` is text and code in an item. What
    a container interrupts is asked once a line, before its first, and indented code is interrupted.
  - A line that starts as another block might can be a table's row (`flow::start`), so `**a** | b`
    and `item | price` head tables.
  - A heading's text is all between its opening and closing sequences (`heading_atx::resolve`), so
    `# #a` and `# a # b` keep their inner `#`.
  - An underline ends its heading: a line of hyphens after one is a thematic break, and a line after
    a quoted one is outside the quote (`document::ends_in_text`). Definitions are nothing to
    underline (`content::is_definitions`).
  - What a last line with no line ending may begin (`<`) is settled before asking if it is lazy, and
    a lazy line of a closing tag is HTML in the container of the text before it
    (`html_flow::interrupts_lazily`).
  - HTML with no end, in a quote that ends the document, ends before the last line ending. Empty
    lines of code in a footnote keep their white space. A code span's line ending at either end is
    taken off as a space is.
  - Containers end before the empty lines after them, and a list or an item is spread only by an
    empty line within it (`src/container_ends.rs`), as micromark's `subtokenize` and
    `mdast-util-from-markdown` say.
  - A label keeps the space after its first word (`normalize_identifier`), so `[a b]` is not defined
    by `[ab]: …`.
  - White space is JavaScript's `\s` (`util::char::classify`), without U+0085 and with U+FEFF, and a
    character of two UTF-16 units is neither that nor punctuation: it may begin an address's domain
    (`https://😀.example`), and `a😀_b_` holds no emphasis.
  - It reads a text in time that grows with its length, whatever it holds. The client reads messages
    on the thread that draws, and upstream takes time in the square of the length over many shapes
    (0.6 seconds over 10,000 characters of ` ``\ `). The trees are the same. What a construct looked
    for to the end of the text and did not find (`tokenizer::Missing`), a title that nothing ending
    a resource came after (`refused_title`), a run of punctuation after an address (`check_trail`),
    and an address refused for its `_` are each read once and kept. `attention::resolve` walks over
    no sequence twice for one kind of closer, `EditMap` finds an edit by its index, brackets around
    more text than the longest identifier are not looked up, `document::ends_in_text` does not walk
    back over the empty lines of code with no closing fence, and `to_mdast` keeps the nodes still
    open beside the tree (`OpenTree`) where upstream walks down from the root at each event.
  - `to_mdast_with_parts` opens no more containers (quotes, list items, and footnote definitions) in
    one another than its caller asks. CommonMark reads each line against every container open before
    it, so hundreds of footnotes nested on one line and the lines after them take time with the
    product of the two however they are read. `aspen_client_markup` asks for one more than
    `MAX_NESTING`, at which the message is its plain text whatever else it holds, so nothing it
    shows depends on this.
  - Its manifest is the published one with a `[workspace]` table and a `[[test]]` for each of its
    tests added and the dev-dependencies removed (upstream's tests and benches, which used them, are
    not published), each marked.
- **Upstream's own fix:** none yet. Drop this fork when a release of markdown-rs reads these as
  micromark does and gives where a link's parts were written: run `tests/` against it, and
  `cargo test -p aspen_client_markup` with the `[patch.crates-io]` entry removed.

### Running its tests

`tests/attention_flanking.rs`, `tests/blocks.rs`, `tests/literal_addresses.rs`, and
`tests/written_parts.rs` hold the changes, each answer as micromark with micromark-extension-gfm
gives it; upstream 1.0.0 fails three of the first's five tests. The published unit tests in `src/`
run too, and `../../markup/tests/growth.rs` holds the time reading takes to the text's length, and
`../../markup/tests/any_text.rs` that no text of a few pieces makes it panic. Like
`gpui_renderer_wgpu`, it is a workspace of its own:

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
  - A misspelled word's text has the attribute `invalid` with the value `spelling`, as Firefox and
    Chromium give it, from AccessKit's spelling error flag, which 0.19.1 drops.
  - A node inside a live region says so, as a browser says an ARIA live region to AT-SPI: its
    `container-live` attribute names the politeness, and the region itself also says `live`. 0.19.1
    announces a live region's changes but says nothing of it otherwise, so a reader browsing the
    tree cannot tell the announcer from any other group.
  - A sorted column heading says which way in its `sort` attribute (`sort_name`: `ascending`,
    `descending`, or `other`), as Chromium says `aria-sort` to AT-SPI. 0.19.1 says nothing of a
    sort, so a reader cannot tell which column a table is sorted by.
  - A busy node is in AT-SPI's busy state, as a browser says `aria-busy`. 0.19.1 drops AccessKit's
    busy flag, so a region standing in skeletons cannot say it waits.
  - A heading says its level in its `level` attribute, as Firefox and Chromium say `aria-level`.
    0.19.1 says no level, so Orca reads every heading without one and cannot move between them by
    level.
  - What opens and closes something (AccessKit's `expanded`) is expandable, and expanded while open,
    as browsers say `aria-expanded`. 0.19.1 drops the flag, so Orca says nothing of a button that
    opens a panel or a menu, neither on reaching it nor as it opens: Return on Insert an emoji opens
    the emoji keyboard in silence.
  - A node with a numeric value that the app also gives in words (AccessKit's `value` beside its
    `numeric_value`) offers those words as its value's text (`PlatformNode::value_text`, which the
    `accesskit_unix` fork serves as the Value interface's `Text`), as browsers say `aria-valuetext`.
    0.19.1 offers the number alone, so Orca reads a slider over uneven steps by its step: the zoom
    at 100% is "5, 41 percent".

  Its manifest has a `[workspace]` table, marked.

- **Upstream's own fix:** none yet. Drop this fork when GPUI's Linux platform moves to an AccessKit
  adapter that says each; run its tests against it first.

### Running its tests

`node::aspen_tests` holds the changes; upstream's unit tests run beside them. It is a workspace of
its own:

```sh
cd client/gpui/forks/accesskit_atspi_common
cp ../../Cargo.lock .   # ignored
cargo test
```

The client's `a11y` driver reads both through AT-SPI, as a screen reader does.

## `accesskit_unix`

- **Upstream:** [AccessKit/accesskit](https://github.com/AccessKit/accesskit), `platforms/unix`,
  version 0.22.1 as published on crates.io (commit `c88605b9`): AccessKit's Linux adapter, which
  `gpui_platform_linux` hands GPUI's tree to and which serves it on the accessibility bus. MIT OR
  Apache-2.0, `LICENSE-MIT` and `LICENSE-APACHE`; the parts derived from Chromium are under
  `LICENSE.chromium`. The package names these files but does not carry them, so they are the
  repository root's at the same commit.
- **Imported in:** the commit "GPUI client: import accesskit_unix 0.22.1 to fork": the published
  manifest, sources, changelog, and README, with the three licence texts.
- **What differs:**
  - The signals saying a node was added or removed (`AddAccessible` and `RemoveAccessible`) carry
    their item as one struct (`one_argument`), the form libatspi reads. 0.22.1 sends the struct's
    fields as arguments of their own, which libatspi refuses with "unknown signature". libatspi
    keeps one object for a node for as long as a screen reader holds it, as Orca holds what it has
    spoken of, and goes on holding it as defunct after the app adds the node again under the same
    id. Orca says nothing of a defunct object, however it is reached: with 0.22.1 what leaves and
    returns under its own id while Orca holds it, as the buttons of a screen drawn again and the
    member list hidden and shown do, is silent from then on. What returns under a new id, as a
    dialog opened again does, is not.
  - The Value interface has its `Text` property (AT-SPI 2.46), the value in the words the app gives
    for it, from the `accesskit_atspi_common` fork's `value_text`. Orca reads it in place of the
    number; 0.22.1 lacks the property.

  Its manifest has a `[workspace]` table and patches in the `accesskit_atspi_common` fork, marked.

- **Upstream's own fix:** AccessKit/accesskit#819, in `accesskit_unix` 0.24.1, on `accesskit` 0.25,
  for the signals; none for the value's text, which 0.24.2 lacks too. GPUI 0.3.0 builds its tree
  with 0.24. Drop this fork when the client moves to a GPUI release on `accesskit` 0.25 or later and
  an adapter that serves the value's text.

### Running its tests

`atspi::bus::aspen_tests` holds the change; upstream's unit tests run beside it. It is a workspace
of its own:

```sh
cd client/gpui/forks/accesskit_unix
cp ../../Cargo.lock .   # ignored
cargo test
```

The client's `a11y` driver checks that what leaves and comes back is live to libatspi, and the Orca
check (`desktop/linux/orca/check.py`) that a slider is said by the value it shows.

## `gpui-component`

- **Upstream:** [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit), `crates/component`,
  version 1.0.0 as published on crates.io (the commit `forks/gpui-kit.commit` names): gpui-kit's
  components, which `gpui-kit` re-exports as `gpui_kit::component`. Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui-component 1.0.0 to fork": the published
  manifest, build script, sources, tests, locales, README, and licence, without cargo's
  `Cargo.toml.orig` and `.cargo_vcs_info.json` or its `Cargo.lock`.
- **What differs:**
  - The Close buttons it draws on dialogs, sheets, alerts, and notifications are named by
    `set_close_label`, which the client calls with its own word in the language it shows
    (`language.rs`); 1.0.0 names them "Close" in every language.
  - `Popover::menu`, `Popover::accessibility_label`, and `Popover::beside` pass through to
    gpui-base's (above), and a dropdown menu's popover is a menu's, which may open beside its
    trigger too (`DropdownMenuPopover::beside`).
  - `TabBar::wraps` has a bar's tabs go on in another row where one has no room for them, as the
    activity tabs do on a phone; 1.0.0's scroll, which hides the last with nothing to say so.
  - The two runs it shapes itself, a diff's line numbers' widths and an input gutter's labels, take
    no room beyond their glyphs (`RunSpacing::default()`, from the `gpui` fork).
  - An icon-only `Button`'s name and its tooltip are one text: a name given alone
    (`accessibility_label`) is shown as its tooltip too, and a tooltip differing from the name fails
    a debug assertion; a hint goes in `accessibility_description`, which is new. A tooltip that
    repeats the name is not said again as the description. An icon-only button with neither name nor
    tooltip fails a debug assertion, and the kit's own (the dock's menu, the search's case, replace,
    previous, next, and close, the sidebar's toggle) are named by tooltips, from strings added to
    `locales/ui.yml`, marked. 1.0.0 shows no tooltip for a button named alone, says a differing
    tooltip after the name, so a pointer and a screen reader can be told different things, and
    leaves those buttons unnamed.
  - A link `Button` (`Button::link`) is in medium weight and underlined only under the pointer, as
    the web client's link buttons are (`linkButtonClass`); 1.0.0's is in the text's weight and
    always underlined.
  - `set_title_bar_height` says a window's application draws a title bar of that height across its
    top, and the overlays the kit draws (dialogs, sheets, notifications) start below it, so a dialog
    leaves the title bar undimmed and its window buttons within reach, as a system title bar is
    left. A dialog's overlay also ends where a touch screen's keyboard covers the window
    (`window_border::dialog_paddings`, from `Window::insets`' `ime`), dimming what can be seen and
    no more, as the web client's modals do, and the dialog keeps the safe area's depth above the
    keyboard too (`window_border::dialog_covered`). 1.0.0 lays its overlays over the whole window.
  - A finger dragged along the `TitleBar` moves the window, and one dragged from a client-decorated
    window's frame (`window_border`) resizes it, its band reaching across the whole shadow outside
    the frame, as the pointer pressed there does; a tap still reaches the bar's controls, and a tap
    on the frame resizes nothing, its press coming as the finger lifts. 1.0.0 moves and resizes the
    window by the pointer alone.
  - A tooltip's margin is one constant (`tooltip::ROOM`) that `Root` gives its tooltip overlay as
    the room a press passes through (gpui-base's `TooltipOverlay::content_room`, above), so a press
    on a tooltip's bubble is the tooltip's and one beside it is what lies beneath.
  - A dropdown or context menu opened from the keyboard (Enter or Space on its trigger, Shift+F10,
    the Menu key) opens on its first item (`PopupMenu::select_first_item`), as WAI-ARIA's menu
    button pattern and the web client's menus do, so Enter at once chooses it; one opened by the
    pointer highlights nothing. 1.0.0 opens every menu on no item, so Enter chose nothing until an
    arrow key moved.
  - `Input::aria_placeholder` and `Textarea::aria_placeholder` give assistive technology a
    placeholder of their own, for a field that draws its own over itself (the message box's, cut
    short on one line), so the field keeps its name and its placeholder apart. 1.0.0 exposes only
    the state's placeholder, which it also draws.
  - `Input::expanded` tells assistive technology whether a combo box's list is open, for a field
    given `role(Role::ComboBox)` whose list is drawn beside it (the member picker's). 1.0.0 says so
    only of the list an input's own state completes from.
  - The theme's `selection_foreground` (`selection.foreground` in a theme's file) is what an input's
    selected text is drawn in; transparent, its default, leaves the text its own colours, as 1.0.0
    does.
  - A text field's menu is worded by `set_text_menu_words`, the touch edit menu and the menu over a
    selection too, which the client calls beside `set_close_label`; it is named by the misspelled
    word it was opened on or by its field (`NativeMenu::accessibility_label`), and Shift+F10 and the
    Menu key open it at the caret, on its first item (`NativeMenu::from_keyboard`). 1.0.0 words it
    in the kit's own locale, names none, and opens it by the pointer alone.
  - A context menu opens on the side of the point with room, turning up or to the left near the
    window's edges (`DeferredMenu::menu`, through `anchored().attach`), as a browser's does. 1.0.0
    only shifts a menu that would overflow, so it covers the point it was opened at.
  - An open context menu, and the fallback native menu, is drawn over gpui-base's `shield` (above),
    so the press that closes it presses nothing else and a right click opens the next menu. 1.0.0
    blocks scrolling alone, and its option to block presses too (`occlude`) blocks the right click.
    Each claims the platform's back gesture (`PopupMenu::claims_back`, by gpui-base's `claims_back`,
    above), which closes it.
  - A right click opens no menu with Shift held, which leaves the press to the platform, nor one a
    control inside claimed (gpui-base's `claim_context_menu`, above), so the input's own menu opens
    inside a trigger; over text selected within the trigger it opens a menu that copies it (a
    `NativeMenu` with Copy). 1.0.0 opens the trigger's menu over all three.
  - Choosing an item of a menu gives focus back to what had it before the menu, and then runs the
    item (`PopupMenu::give_focus_back`), so a dialog the item opens gives focus back there as it
    closes. In 1.0.0 the dialog remembers the menu, which is gone by then, and focus is left on
    nothing.
  - A menu item marked `keeps_menu_open` leaves the menu open when chosen, so a list of toggles (a
    member's roles) can be worked through; `PopupMenu::refresh` rebuilds an open menu keeping its
    highlight, so its ticks follow what changed. A submenu may show a detail beside its label
    (`submenu_with_detail`), read after the label, as the level in force beside Notifications, or
    draw its whole row (`PopupMenuItem::drawn`), its label and detail then only read, and be ticked,
    as each status in the status menu is with its mark and what it does. 1.0.0's submenu is a label
    alone and is never the choice in force.
  - `Dialog::beside` shows a dialog as a popover over what opened it, below it at its start or above
    where there is no room below, leaving the window undimmed; it closes on a press outside and
    keeps the focus as any dialog does, so a person's card opens by their name or at the point their
    menu opened, as the web client's popover does. `Dialog::beside_end` shows one at the end of what
    opened it, centred on it, or at its start where there is no room at its end, as a list row's
    card does (`placement="end"`). 1.0.0 places every dialog in the window's middle over a dim.
  - `Dialog::accessibility_label` names a dialog for assistive technology without drawing a title,
    for one whose contents head themselves, as a person's card is headed by their name within it.
    1.0.0 names a dialog only by the title it draws.
  - `Dialog::bottom_sheet` shows a dialog as a sheet across the window's bottom
    (`dialog/bottom_sheet.rs`), as tall as what it holds up to most of the window, clear of the
    system bars and the on-screen keyboard, with a handle in place of its title, which still names
    it. It slides as a `Sheet` does, follows a finger pulled down, and goes the way the finger was
    thrown or, let go at rest, the way it is mostly; a pull where something can still scroll up
    scrolls that (`bottom_sheet_scrolls_up`, for content that scrolls by itself). A press above it,
    Escape, and the platform's back gesture, as of any dialog, put it away, and focus starts on the
    sheet rather than on its first control. The kit's own `Sheet` opens beneath every dialog, one at
    a time, and follows no finger. A dialog opening over another or in its place dims the window at
    least as much as that one does (`overlay_beneath`), where 1.0.0 lightens it and dims it again.
  - `Dialog::fills` has a dialog fill the window, with no margin, border, or rounded corners, clear
    only of the window's insets, and open with the focus on itself rather than on its first control.
  - `notification::ToastRegion`, drawn inside a positioned element, shows the notifications within
    it, by their anchors and its own margins, as the web client's toasts drop in over the top of a
    channel's messages; while none is drawn, or a dialog or sheet is open over it, they show in the
    window's layer. 1.0.0 shows them only at the window's edges. The window's layer stays over the
    dialogs however many the window has opened (gpui-base's `stacked_at`, above), where 1.0.0 comes
    to draw dialogs over it as a window opens more of them. A press on them leaves the focus where
    it is, so a dialog beneath still hears Escape; 1.0.0 gives them the focus. Tab comes to each
    stack of them, which is a region named "Notifications" (`Notification.region`), as the web
    client's toast region is; 1.0.0's stack has no role, so a screen reader Tab brings to it says
    only the window.
  - Each dialog, sheet, notification, tooltip, fallback native menu, and touch selection menu is
    drawn in the `gpui` fork's `contained`, and each dialog's and sheet's builder run by its
    `Window::attempt`, so a panic in one closes it alone (`WindowState::dialog_failed`,
    `sheet_failed`, `NotificationList::discard`): at once, giving back the focus and calling its
    `on_close` as closing it does, and, for a dialog or a sheet, calling what the application set
    with `on_layer_failed`. 1.0.0's end the application.
  - A press inside a menu keeps the window's text selection (`keep_text_selection`), so an item that
    copies the selection finds it, as a browser's menus do; 1.0.0's menus clear it on the press that
    chooses the item.
  - A finger opens a context menu only where the trigger says: where it claims the press
    (`ContextMenu::claims_long_press`), as a link drawn inside a message's text does, or with a menu
    of its own for a finger (`ContextMenu::held_menu`), which opens centred beneath the trigger, or
    above it without room beneath, rather than under the finger. Either opens as the press is
    captured, before a tooltip or text selection inside the trigger can take it as it bubbles. 1.0.0
    opens every context menu on a long press away from text a press may select, which on a touch
    screen is the application's to answer, and after whatever inside it took the press.
  - `Slider::accessibility_value_text` and `Slider::accessibility_description` pass through to
    gpui-base's (above), and a test holds that a press on its thumb focuses it (gpui-base's change
    above).
  - A `RadioGroup` is named and described to assistive technology itself
    (`RadioGroup::accessibility_label`, `RadioGroup::accessibility_description`), rather than by a
    second group drawn around it.
  - A `Skeleton` stands still wherever motion is reduced: where `App::reduce_motion` is set, and
    where the system asks for less motion (gpui-base's `SystemReducedMotion`, above) though the
    application keeps the flag for its own setting, as the web client's skeletons stop under
    `prefers-reduced-motion`. 1.0.0 reads the flag alone.
  - A dialog, an alert among them, fades in growing from the theme's `zoom_enter` where it comes to
    rest (`DialogEntrance::Grow`, the default), as the TypeScript client's `motion-dialog` does, so
    it travels nowhere on a device that reduces motion and a press as it opens reaches what it was
    aimed at. 1.0.0's default slides a dialog down from the window's top.
  - A sheet slides its whole size in from its edge over the theme's slow duration on the curve
    things move along (`Sheet::motion_transition`) and, closed, slides back out before it goes, as
    the TypeScript client's drawer does; the window state keeps the closed sheet
    (`WindowState::closing_sheet`) drawn, without its dim's press or its surface's occlusion, until
    its presence has gone, as it keeps a closing dialog. Where the device reduces motion
    (gpui-base's `SystemReducedMotion`, above) it fades in place instead. 1.0.0 slides a sheet 100
    pixels over 150 ms as it opens and removes it at once when it closes.
  - A finger may hold a sheet partly out (`WindowExt::hold_sheet`), which then follows it with its
    dim as far along, and let go of it (`release_sheet`, or `close_sheet`), which takes it the rest
    of the way from where it is; `Sheet::on_scroll` hears the pans over it and over what it darkens.
    1.0.0's sheets only open and close.
  - Where the application sets gpui-base's `PopupDeparture` (above), a dismissed context menu and a
    dismissed dropdown menu are drawn, without the context menu's cover over the window, while they
    leave (`Departing`; a dropdown's through its `Popover`), and a dropdown menu keeps the menu it
    built until it opens again, when it builds a new one. A submenu closing, as its item loses the
    selection or its menu closes, is drawn the same way while it leaves
    (`PopupMenu::note_submenu_departure`). 1.0.0 drops each the moment it closes.
  - Where the application sets gpui-base's `PopupArrival` (above), a select list's dropdown
    (`dropdown_popup`), a context menu, a submenu (from the inline end), and the touch selection's
    edit menu arrive from the side they open on, as every other popup does, and a tooltip shown
    afresh adds no motion of its own to its positioner's. 1.0.0 slides a dropdown 8 pixels from
    above whichever side it lands on and a tooltip 4 pixels from below, and shows menus in place.
  - Under a finger (the `gpui` fork's `Window::touch_area`) a menu's items are 40 pixels high, since
    they stand one against the next, a check box's and a radio button's words are padded apart from
    the next's, and a text field's frame answers one near it. 1.0.0 draws them as beside a mouse.
  - A dialog is centred in, and no larger than, what the system leaves of the window, and a context
    menu and a submenu keep out from under what it draws over the edges. 1.0.0 goes by the window.
  - A dialog is drawn on the theme's `popover`, 20 pixels in from its edge in a window at least 640
    wide and 16 in any other, with 16 between its title, what it holds, and its footer; its title is
    `text_lg`, and wraps before the Close button, whose icon stands level with the end of what the
    dialog holds. One shown as a popover (`Dialog::beside`) keeps 1.0.0's room and title, and a
    dialog that is `centered` opens in the middle over another dialog too, where 1.0.0 sets each 16
    pixels below the last.
  - A field of the medium size has text the size of the text around it, 12 pixels in from its edge,
    and one of a single line is 2.625rem tall. 1.0.0's are 2rem tall, their text `text_sm`.
  - A button shown loading says it is busy (`aria_busy`) to assistive technology. 1.0.0 shows the
    spinner alone.
  - An icon given a size of its own keeps it in a button (`ButtonIconVariant::with_size`), and a
    menu item's icon given none is drawn 14 pixels across, as tall as the item's text. 1.0.0 draws a
    button's icon at the button's size whatever it was given, and a menu item's at 12.
  - Under forced colours (`App::forced_highlight` above) the track of a slider and of a progress bar
    is the theme's text colour, so it shows apart from its ground and from the part filled in.
  - A button is drawn as the TypeScript client's kinds of button are. A ghost button of an icon
    alone is in the muted ink, in the full ink on the hover ground while pointed at, and in the
    accent with no ground while on. An outlined button, one that would delete among them, stands on
    the ground it is on, and one chosen of several takes the accent for its border and ink on the
    chosen row's ground. A filled button's label is medium in weight, as any large one's is, and a
    filled danger button fades while pointed at. A disabled button keeps its colours and fades
    whole. The ground of inputs is a colour of the theme's own (`input.background`). 1.0.0 draws
    icon buttons in the full ink, fills an outlined button and tints a danger one, tints what is
    disabled, and mixes the ground of inputs from their border or takes the window's.
  - A button with a label is as tall as the line it is set in and 2, 4, 6, or 8 pixels above and
    below it at its four sizes, an extra small one's text 12 pixels and a large one's 16, with its
    border, where it has one, outside that; a medium one of no variant, a select's, has 8. 1.0.0's
    are 20, 24, 32, and 32 pixels tall, border and all.
  - An outlined toggle is a chip, as the TypeScript client's `toggleChipClass`: in the muted ink on
    the ground it stands on, 1.875rem tall at the medium size, and, pressed, in the accent for its
    border and ink on the chosen row's ground. 1.0.0 fills an outlined toggle with the window's
    ground, and a pressed one with the accent ground in the accent's foreground.
  - A pill tab is rounded as a button is, and the chosen one is drawn as a chosen row of a list is,
    on `list_active` in `link_active`, as the TypeScript client's tabs are. 1.0.0 rounds pills fully
    and fills the chosen one with the primary colour.

  Its manifest has a `[workspace]` table, marked.

- **Upstream's own fix:** none yet. Drop this fork when a release of gpui-kit names its Close
  buttons in the app's language, and call what it offers from `language.rs`, keeps an icon-only
  button's name and tooltip one text and names every one, starts its overlays below an application's
  title bar, opens a menu opened from the keyboard on its first item, lets a field expose a
  placeholder it does not draw, places and chooses context menus, lets a context menu claim a long
  press over text, keeps menus open, keeps a selection through a menu, shows a dialog beside what
  opened it or as a sheet a finger pulls down, shows its notifications within a region the app
  draws, stops a skeleton's pulse where the system reduces motion, slides a sheet its whole size in
  and out, moves its popups in from the side they open on and fades them out as they close, goes on
  when a dialog, a sheet, or a notification fails to draw, and moves and resizes a window by a
  finger, as above.

### Running its tests

Its unit tests read assets, themes, and fixtures from elsewhere in the gpui-kit repository and do
not compile here. `forks/kit-tests.sh` runs them, the whole set, with this fork's sources and
gpui-base's laid over a checkout of gpui-kit at the commit `forks/gpui-kit.commit` names, whose own
`gpui` the forks here replace, with the client's toolchain; CI's forks' tests run it too. It takes a
checkout from `ASPEN_GPUI_KIT_DIR`, and fetches one where none is there:

```sh
ASPEN_GPUI_KIT_DIR=<gpui-kit> client/gpui/forks/kit-tests.sh
```

## `gpui_platform_linux`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui),
  `crates/gpui_platform_linux`, version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit
  `531fd5df`): GPUI's Wayland and X11 platform. Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui_platform_linux 0.3.0 to fork": the published
  manifest, sources, and licence.
- **What differs:** its windows implement the `gpui` fork's `PlatformWindow::set_shown`, so the
  desktop app hides its window in the tray and shows it again with everything in it:
  - On Wayland a toplevel hides by committing no buffer, which unmaps it, and shows by committing
    afresh, as a window that has just opened does: the compositor configures it, and the frame drawn
    for that configure maps it. Until then its frame loop waits for the configure and draws nothing.
    xdg-shell has an unmapped toplevel forget every attribute it was given, so the window keeps its
    title, minimum size, and parent and gives them again, with its app id, maximum size, decoration
    mode, modality, and maximized and fullscreen states, before the commit that maps it
    (`WaylandXdgSurfaceState::give_attributes`). Popups and layer surfaces are not hidden.
  - On X11 a window hides by being withdrawn as ICCCM asks (unmapped, with a synthetic `UnmapNotify`
    sent to the root window), and shows by being mapped again.
  - On both, a window opened unshown makes no first map (Wayland's first commit) until it is shown,
    and reads as hidden until then.

  A Wayland toplevel also carries the icon `WindowParams::icon` gives it, over xdg-toplevel-icon-v1
  (staging, `wayland-protocols`' `staging` feature) where the compositor has it, as X11 carries it
  in `_NET_WM_ICON` (`wayland/window_icon.rs`): the pixels premultiplied into a `wl_shm` buffer at
  scale 1, kept with the icon for as long as the window lives. An unmapped toplevel forgets its icon
  with its other attributes, so it is given again in `give_attributes`. A compositor without the
  protocol finds the icon by the app id, in the launcher entry of that name, as upstream's windows
  always are. The `gpui` fork's `WindowOptions::icon` and `WindowParams::icon` say so.

  It says which kinds of pointer are attached (the `gpui` fork's `Platform::pointers`), and tells
  the app of each change: on Wayland the seat's capabilities, its pointer fine and its touch coarse;
  on X11 the XInput devices, read again on each change of the device hierarchy, an enabled slave
  pointer with a direct touch class being a touchscreen and any other a fine pointer, but for the
  XTest device every server has, which its `XTEST Device` property marks (`attached_pointers`).
  Upstream says nothing of them.

  A touchscreen's touches reach the app as GPUI's raw `TouchEvent`s, from which the `gpui` fork's
  recognizer makes its taps, scrolls, and long presses (`linux/touch.rs`, keyed through the `gpui`
  fork's `TouchIds`): on Wayland from the seat's `wl_touch`, taken while the seat has a touchscreen,
  each frame's events delivered together; on X11 from XInput 2.2's touch events, which each window
  selects where the server has them, so the server sends it no pointer events emulated from a
  finger. A touch is heard to its end by the window it began in, in that window's coordinates, and a
  touch put down ends a composition as a button's press does. A move or resize a window asks for
  follows the finger that pressed, where a finger pressed last: on Wayland by the serial of the
  latest press of a button or a finger (`SerialTracker::pointing_press`), on X11 from where the
  finger is (`_NET_WM_MOVERESIZE`), not where the pointer is. The compositor or window manager takes
  that finger, and may never end it to the client, so the window cancels its touches in flight as it
  asks. A popup's grab names the latest press of a key, a button, or a finger, and a finger's press
  serves a selection and an activation token as a button's does. Upstream has no touch on Linux: a
  Wayland touchscreen does nothing, and X11 sends only the pointer events it emulates from one
  finger.

  Its manifest has a `[workspace]` table and patches in the `gpui`, `gpui_renderer_wgpu`,
  `cosmic-text`, `harfrust`, and `accesskit_atspi_common` forks, so it builds on what the client
  builds, all marked.

- **Upstream's own fix:** none. Drop this fork when a GPUI release can hide a window and show it
  again on Linux, called from `aspen_gpui::background`, gives a Wayland window its icon, says which
  pointers are attached, and takes a touchscreen's touches, moving a window by a finger.

### Running its tests

Upstream's unit tests run here, with their `test-support` feature. It is a workspace of its own,
whose own members' features (`screen-capture`) name `windows-capture` for Windows through two
dependents the client never builds together, so the copied lockfile's version, which only one of
them takes, is moved to one both take:

```sh
cd client/gpui/forks/gpui_platform_linux
cp ../../Cargo.lock .   # ignored
cargo update -p windows-capture --precise 1.4.4
cargo test --features test-support
```

Aspen's own test, `delivery_tests` in `src/linux/system_notifications.rs`, shows a system
notification to a recording notification service on a D-Bus daemon of its own and clicks it there,
checking what the service was asked to show and the response the app receives. It needs
`dbus-daemon`, as upstream's power profile test does, and shares that test's `TestBus` and the
display mode tests' `run_scenario_in` (made visible to the crate, each marked).

Hiding and showing need a compositor, which no unit test has. On Wayland the desktop shell check
(`client/gpui/desktop/linux/shell/check.py`) hides the window and shows it again in a nested KWin,
from the tray, a second launch, and a start at sign-in, and reads from the app's Wayland requests
that the icon is given at 128 px and given again each time the window shows. On X11, run the desktop
app in a nested `kwin_wayland --virtual --xwayland` with `WAYLAND_DISPLAY` unset, close its window,
and show it again from the tray, checking that it comes back drawn, titled, and as large as it was.

Which pointers are attached needs a display server as well; the app logs them as it starts
(`the pointers attached are …`). In a nested `kwin_wayland --virtual --xwayland`, which has no
pointing device, Wayland and X11 (with `WAYLAND_DISPLAY` unset) each say neither kind, X11's XTest
device left out. The client's `touch_only` driver follows a change through the test platform.

## `gpui_platform_web`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui),
  `crates/gpui_platform_web`, version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit
  `531fd5df`): GPUI's browser platform. Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui_platform_web 0.3.0 to fork": the published
  manifest, sources, and licence.
- **What differs:**
  - `WebPlatform::on_graphics_unavailable` tells the application that the browser gives it neither
    WebGPU nor WebGL2 to draw with, so the client says so on its own failure page, in the reader's
    language. 0.3.0 writes an English sentence on the page.
  - Its text system passes faces under a family of the caller's and lazy faces (`add_fonts_as`,
    `add_lazy_fonts`) to the one it draws with, which 0.3.0 drops. What waits for a lazy face on its
    way is drawn as a space (`blank_waiting`), as a browser draws text whose `@font-face` it is
    still fetching, rather than as the box of a missing glyph.
  - `CanvasFontFallback::EveryGrapheme` has the browser's own fonts draw any grapheme no loaded font
    has, as they do for a page of HTML: letters under marks no one font has together, emoji asked
    for as text, a script whose font could not be fetched. 0.3.0 offers it for emoji and Han, kana,
    and hangul alone. Each such grapheme is drawn by itself, so letters that join stand apart.
  - It reports the text size the browser's reader chose (`Platform::text_scale_factor`), read from
    the page's root font size and followed as it changes (`root_font.rs`). 0.3.0 reports none.
  - The accessibility tree is kept as elements over the canvas (`accessibility.rs`, by the
    `accesskit_dom` crate beside `client/gpui/app`), and the document's focus follows the app's
    among them, the fields an IME types through (`ime_mirror.rs`) standing for the text field that
    is focused. Keys are heard on the elements' container. 0.3.0 gives a screen reader an empty
    page, with a field that is always focused and says nothing.
  - Text copied where the Clipboard API is missing or refuses is copied with the browser's copy
    command (`clipboard.rs`). 0.3.0 calls a method of `undefined` on a page that is not secure,
    which aborts the app, and drops a refusal.
  - A finger's pointer events reach the app as GPUI's raw `TouchEvent`s, each touch's id from the
    `gpui` fork's `TouchIds`, keyed by the browser's pointer id, which a browser hands out again.
  - On a Mac, where Safari and Chrome give a mouse wheel's notches in pixels, they are told apart
    from a trackpad's travel (`wheel.rs`) and sent as `ScrollSource::Notches`. 0.3.0 sends both as
    the same precise scrolling.
  - Full screen is the whole page's, the elements over the canvas with it, and the application hears
    of the window entering and leaving it, as the browser leaves it on Escape without the page
    seeing the key. 0.3.0 makes the canvas alone full screen and says nothing.
  - It shows elements of the page inside the window (`native_view`, `native_views.rs`, over the
    `gpui` fork's `NativeView`): each lies under the canvas, is placed as each scene is drawn, and
    has the pointer where it shows uncovered, the scrolling it has a use for, and the keyboard by a
    press or by Tab. The canvas takes no pointer itself: an element over it does, in pieces around
    what the views have. 0.3.0 has no native views outside macOS.
  - The window says it has or lost the focus once what the page is doing is done
    (`refresh_active_status_soon`). The browser says so as it moves the focus, which may be while
    the application handles the key that moved it; 0.3.0 tells the application then, which cannot
    hear it, so the window is taken to be as it was.
  - Each move of a finger, and each scroll of a wheel, is passed on with how long it waited to be
    heard (`PlatformWindow::input_delay`), and behind a slow frame the moves the browser folded into
    one are passed on singly (`earlier_moves`), so a throw keeps its speed. 0.3.0 passes on the last
    alone, as though it had just happened, and a finger in full flight seems to have stopped.
  - `WindowInsets::ime` is what a touch screen's keyboard hides of the canvas, at its foot and,
    where WebKit scrolls the page to show the field typed in, at its top. 0.3.0 tells it only
    through `Window::visual_viewport_bounds`, and leaves `ime` empty in a browser.

  Its manifest has a `[workspace]` table, patches in the `gpui`, `gpui_renderer_wgpu`,
  `cosmic-text`, and `harfrust` forks, so it builds on what the client builds, and names the crates
  its native tests use, which the published one leaves to upstream's workspace, all marked.

- **Upstream's own fix:** none. Drop this fork when a GPUI release has each of these and no other
  change here is left.

### Running its tests

Upstream's unit tests run here natively, over the parts of the crate that need no browser:

```sh
cd client/gpui/forks/gpui_platform_web
cp ../../Cargo.lock .   # ignored
cargo test
```

What draws in a browser is checked by the web build's driver (`client/gpui/web/drive/check.mjs`,
which `client/AGENTS.md` describes).

## `gpui_platform_macos`

- **Upstream:** [zed-industries/gpui](https://github.com/zed-industries/gpui),
  `crates/gpui_platform_macos`, version 0.3.0 as published on crates.io (the `v0.3.0` tag, commit
  `531fd5df`): GPUI's macOS platform (AppKit windows, the app delegate, menus, the pasteboard,
  system notifications, and AccessKit's macOS adapter). Apache-2.0, `LICENSE-APACHE`.
- **Imported in:** the commit "GPUI client: import gpui_platform_macos 0.3.0 to fork": the published
  manifest, sources, and licence, without cargo's `Cargo.toml.orig`, `.cargo_vcs_info.json`, and
  `Cargo.lock`.
- **What differs:** its windows implement the `gpui` fork's `PlatformWindow::set_shown`, so the
  desktop app hides its window in the Dock and shows it again with everything in it: a window hides
  by being ordered out (`orderOut:`) and shows by being ordered in where it was (`orderFront:`). An
  ordered-out window is not visible to AppKit, so the Dock's click asks the app to reopen
  (`applicationShouldHandleReopen:hasVisibleWindows:`, GPUI's `on_reopen`), which shows it.

  Its app delegate answers `applicationShouldTerminate:`, which AppKit asks before any quit, through
  the `gpui` fork's `Platform::on_should_quit`: the app's own quit (`quit`, which marks it) goes on,
  and any other (the Dock's Quit, logging out, shutting down) is the app's to answer, at once or by
  holding it (`NSTerminateLater`) until `quit` or `cancel_quit` gives AppKit the answer
  (`replyToApplicationShouldTerminate:`) on the main queue. Upstream's delegate does not answer, so
  AppKit quits at once whatever the app is doing.

  A screen reader asking what has focus is told what the app focused, where upstream answers with
  the window. AppKit asks the window's first responder, GPUI's view, but AccessKit's adapter serves
  the window's content view, the view's parent (`SubclassingAdapter::for_window`), so the view asks
  the content view (`accessibility_focused_ui_element`). The adapter is not made on the view itself
  because AppKit already observes the first responder by key-value observing, whose class the
  adapter's own subclass would replace. The window also tells the adapter whether the view has the
  keyboard as it makes the adapter (`a11y_init`), not only when the window's key status or first
  responder later changes: the window is made key before the adapter is made, and upstream's adapter
  goes on thinking the view unfocused.

  It reports the system's Text size (System Settings > Accessibility > Display > Text size) through
  the `gpui` fork's `Platform::text_scale_factor` and `on_text_scale_factor_change` (`text_size`),
  where upstream reports none. macOS documents no way for an AppKit app to read it, so the platform
  reads what the setting writes: `com.apple.universalaccess`'s `FontSizeCategory`, whose `global`
  names one of 15 notches. Each notch's factor is the body size Apple's own apps give it, measured
  (9 to 42 pt), over the default notch's 13 pt; the default, an absent value, and a name no notch
  has are 1. The value is read through an `NSUserDefaults` suite of the domain, which a launch
  argument (`-FontSizeCategory '{global = AX2;}'`) overrides, and followed by key-value observing
  the suite, which hears System Settings' writes. Moving the slider writes more than once a notch,
  so a change is read again 100 ms after it is first heard (`SETTLE`) and reported only when the
  factor differs. A headless platform reports 1, as Linux's does.

  Its pasteboard's tests hold a copied picture too: written as `public.png`, which other apps paste,
  and read back whole (`a_copied_picture_reads_back`).

  Its manifest has a `[workspace]` table, patches in the `gpui`, `gpui_platform_apple`,
  `gpui_renderer_wgpu`, `cosmic-text`, and `harfrust` forks, so it builds on what the client builds,
  and a `[[test]]` added, all marked.

- **Upstream's own fix:** none. Drop this fork when a GPUI release can hide a window and show it
  again on macOS, and call that from `aspen_gpui::background`.

### Running its tests

Its library's tests, upstream's and Aspen's, need `test-support`. Aspen's `tests/hide.rs` opens real
windows, so it runs on a Mac signed in at its screen (over SSH as well), on AppKit's main thread
(`harness = false`): it hides a window and shows it again, and opens one unshown, checking which
windows AppKit counts as visible after each. `tests/terminate.rs` runs AppKit's event loop the same
way and asks it to quit the app from that loop, as the Dock's Quit arrives: the app holds the quit
and keeps running, stays, is asked again, and quits by answering. `tests/focus.rs` opens a window
with a field focused, makes the app active so the window is key, and asks `NSApplication` what has
focus, as the system's accessibility server does for a screen reader, until it answers with the
field. `tests/text_size.rs` follows a domain of the test's own
(`com.aspen-chat.gpui-platform-macos.text-size-test`) that the test binary, started again, writes,
as System Settings writes `com.apple.universalaccess`: each change is reported, a notch written
again is not, a burst of five writes 10 ms apart, each heard as it is made, is reported once, at its
last, and a removed value is the default; the domain's plist is deleted before and after. It then
starts itself with the setting as a launch argument and checks the platform reports it. The Mac's
own settings are never written, and the launch argument stands in front of the Mac's setting.
`runtime_shaders` compiles the Metal shaders at run time, for a Mac without Xcode's Metal Toolchain.
CI runs all four in `gpui-macos`:

```sh
cd client/gpui/forks/gpui_platform_macos
cp ../../Cargo.lock .   # ignored
cargo test --features runtime_shaders,test-support
```

## `accesskit_macos`

- **Upstream:** [AccessKit/accesskit](https://github.com/AccessKit/accesskit), `platforms/macos`,
  version 0.26.3 as published on crates.io (commit `c88605b9`): AccessKit's macOS adapter, which
  `gpui_platform_macos` hands GPUI's tree to and which answers VoiceOver and every other client of
  the macOS accessibility API. MIT OR Apache-2.0, `LICENSE-MIT` and `LICENSE-APACHE`; the parts
  derived from Chromium are under `LICENSE.chromium`. The package names these files but does not
  carry them, so they are the repository root's at the same commit.
- **Imported in:** the commit "GPUI client: import accesskit_macos 0.26.3 to fork": the published
  manifest, sources, changelog, and README, with the three licence texts.
- **What differs:**
  - A heading's role is `AXHeading` (AppKit's `NSAccessibilityHeadingRole`), the role WebKit and
    Chromium give headings, and it says its level: as `AXHeadingLevel` (macOS 26), and as its value,
    where WebKit and Chromium put it for earlier releases. 0.26.3 says `Heading`, a role VoiceOver
    does not know, so VoiceOver can neither tell a heading nor move between headings. This is
    AccessKit/accesskit#830's change, adapted to 0.26.3's API.
  - A table answers for its structure, also from #830: its rows (its own and those of its row
    groups), how many rows and columns it has, its column headers, and each row's and cell's place
    in it. A count or index the app does not give is withheld (`isAccessibilitySelectorAllowed:`)
    rather than said as 0. The client draws no table yet; this comes with #830 so the fork carries
    it whole.
  - A scroll view's role is `AXScrollArea`, as WebKit and Chromium say one. 0.26.3 says `AXUnknown`,
    and VoiceOver says nothing of an unknown role as focus comes into it, nor its name: the message
    list, among others, is silent.

  Each change is marked `Aspen fork:`. Its manifest has a `[workspace]` table, marked.
  `gpui_platform_macos`'s manifest patches this fork in, so that fork's tests build on it too.

- **Upstream's own fix:** AccessKit/accesskit#830, open, for the heading and the tables; none for
  the scroll view. GPUI 0.3.0 builds on 0.26. Drop this fork when the client moves to a GPUI release
  whose `accesskit_macos` has both.

### Running its tests

`node::aspen_tests` holds the changes, since upstream has no unit tests of the adapter's roles; they
read a node's role, value, and a table's rows from a tree made in the test, with no window. It is a
workspace of its own, built on macOS only. CI runs it in `gpui-macos`:

```sh
cd client/gpui/forks/accesskit_macos
cp ../../Cargo.lock .   # ignored
cargo test
```

The client's `ax` driver audits the tree a running app answers with, and fails on a role VoiceOver
does not know.

## `symphonia-format-isomp4`

- **Upstream:** [pdeljanov/Symphonia](https://github.com/pdeljanov/Symphonia),
  `symphonia-format-isomp4`, version 0.6.1 as published on crates.io: Symphonia's MP4 and QuickTime
  demuxer, which the media player (`client/gpui/media`) reads those files with. MPL-2.0, `LICENSE`.
- **Imported in:** the commit "GPUI client: import symphonia-format-isomp4 0.6.1 to fork": the
  published manifest, README, sources, and licence, without cargo's `Cargo.toml.orig`,
  `.cargo_vcs_info.json`, and `Cargo.lock`.
- **What differs:** 0.6.1 was written for sound, and stamps and seeks a video track as it would a
  track of sound. The fork reads what a video track needs to be played in step with its sound:
  - The composition time atom (`ctts`, and `trun`'s offsets in fragmented files), so a packet's
    timestamp is when it is presented rather than when it is decoded. 0.6.1 leaves `ctts` unread, so
    the pictures of video with B-frames come out of order.
  - The sync sample atom (`stss`), so a seek lands on a sample a decoder can start from: the last
    sync sample at or before the time asked, and the seek answers the time it landed on. 0.6.1 lands
    on any sample, from which a video decoder shows nothing or garbage until the next key frame.
  - The first edit of a track's edit list (`elst`), so the media time it starts at (an encoder's
    priming, or the delay B-frames put before the first picture) is time zero, after any empty
    edits, and the edit's length is the track's. 0.6.1 stamps every track from the start of its
    media, so a file's sound and picture start at different times. Later edits are not applied.
  - An HEVC decoder configuration (`hvcC`) of up to 64 KiB, as phones write with their HDR metadata,
    where 0.6.1 refuses one over 1 KiB.
  - A read after the end of a file that seeks back (`read_raw_boxed_slice_exact`) is answered, where
    0.6.1 fails every read after the first that reached the end, so a file that ended could not be
    played again from a seek.
  - A seek past a track's end leaves the track at its end, where 0.6.1 fails the seek.

  Its manifest has a `[workspace]` table, marked.

- **Upstream's own fix:** none in a release. Drop this fork when a Symphonia release reads `ctts`,
  `stss`, and edit lists, and the media crate's checks (`probe`, `player`, and `video`) pass on it.

### Running its tests

The fork's own unit tests (`ctts` and `stss`) run here; the published crate has none. The media
crate's checks hold the rest, over the fixtures in `client/gpui/media/tests/fixtures`. It is a
workspace of its own:

```sh
cd client/gpui/forks/symphonia-format-isomp4
cp ../../Cargo.lock .   # not ignored: remove it afterwards
cargo test
rm Cargo.lock
```
