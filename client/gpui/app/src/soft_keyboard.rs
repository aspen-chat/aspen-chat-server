//! A touch screen's own keyboard, and the emoji keyboard docked where it stands
//! (`EmojiKeyboard.tsx` with `theme/visibleArea.ts`). The window keeps its size whatever the
//! keyboard covers of it, and `Root` keeps everything clear of that by its padding at the foot
//! ([`foot`]). While an emoji keyboard is docked there the padding is none: the emoji keyboard
//! reaches the window's foot itself, as tall as the device's own was, so the two take each other's
//! place without anything above them moving. Put away as the device's rises, its room stays until
//! that one has come and gone, or for [`HANDOVER`] where none comes, as when an attached keyboard
//! types; put away with nothing to type in ([`dismiss`]), its room goes at once.

use crate::layout::touch_only;
use aspen_client_core::net::Storage;
use aspen_client_core::soft_keyboard::{KeyboardHeights, Page};
use gpui_kit::{App, Global, Pixels, Window, px};
use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// How long an emoji keyboard put away keeps its room for the device's own to rise in.
const HANDOVER: Duration = Duration::from_secs(1);

struct SoftKeyboard {
    storage: Rc<dyn Storage>,
    heights: KeyboardHeights,
    /// Each emoji keyboard's place, for as long as its field keeps it.
    stands: Vec<Weak<Stand>>,
}

impl Global for SoftKeyboard {}

/// What is at an emoji keyboard's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Open,
    /// Put away, its room kept for the device's keyboard, which has not risen yet.
    Awaiting,
    /// Put away, and the device's keyboard in its room.
    Covered,
    Gone,
}

/// One emoji keyboard's place.
pub struct Stand {
    place: Cell<Place>,
    /// Whether it stands at the window's foot, where the device's keyboard does.
    docked: bool,
    /// Whether the field it belongs to has been drawn since the window's foot was last settled: a
    /// conversation no longer on the screen may still hold its box.
    drawn: Cell<bool>,
}

pub fn install(storage: Rc<dyn Storage>, cx: &mut App) {
    if !cx.has_global::<SoftKeyboard>() {
        cx.set_global(SoftKeyboard {
            heights: KeyboardHeights::stored(&*storage),
            storage,
            stands: Vec::new(),
        });
    }
}

/// How much of the window's foot the device's keyboard covers.
fn cover(window: &Window) -> Pixels {
    if touch_only() {
        window.insets().ime.bottom
    } else {
        px(0.)
    }
}

fn page(window: &Window) -> Page {
    let size = window.viewport_size();
    Page {
        width: size.width.into(),
        height: size.height.into(),
    }
}

/// What `Root` keeps clear at the window's foot, as it draws, taking in what the device's keyboard
/// covers by now: each emoji keyboard's place follows from that before it is drawn.
pub fn foot(window: &Window, cx: &mut App) -> Pixels {
    let clear = window.insets().effective().bottom;
    if !cx.has_global::<SoftKeyboard>() {
        return clear;
    }
    let cover = cover(window);
    let keyboard = cx.global_mut::<SoftKeyboard>();
    keyboard
        .heights
        .risen(page(window), cover.into(), &*keyboard.storage);
    keyboard.stands.retain(|stand| stand.strong_count() > 0);
    let mut docked = false;
    for stand in keyboard.stands.iter().filter_map(Weak::upgrade) {
        stand.follow(cover);
        docked |= stand.drawn.take() && stand.docked && stand.place.get() != Place::Gone;
    }
    if docked { px(0.) } else { clear }
}

/// Puts whatever keyboard is up away, as a drag on the messages does on iOS: the field typed in
/// lets the focus go, and the device's keyboard with it, and every emoji keyboard goes with its
/// room.
pub fn dismiss(window: &mut Window, cx: &mut App) {
    if window.is_text_input_focused() {
        window.blur(cx);
    }
    if let Some(keyboard) = cx.try_global::<SoftKeyboard>() {
        for stand in keyboard.stands.iter().filter_map(Weak::upgrade) {
            stand.place.set(Place::Gone);
        }
        window.refresh();
    }
}

impl Stand {
    /// The place of an emoji keyboard opening, `docked` where it stands at the foot of a touch
    /// screen's window.
    pub fn open(docked: bool, cx: &mut App) -> Rc<Stand> {
        let stand = Rc::new(Stand {
            place: Cell::new(Place::Open),
            docked,
            drawn: Cell::new(true),
        });
        if cx.has_global::<SoftKeyboard>() {
            cx.global_mut::<SoftKeyboard>()
                .stands
                .push(Rc::downgrade(&stand));
        }
        stand
    }

    pub fn is_open(&self) -> bool {
        self.place.get() == Place::Open
    }

    pub fn is_docked(&self) -> bool {
        self.docked
    }

    /// How tall its room is, from the window's foot where it is docked; `None` once it has gone.
    pub fn room(&self, window: &Window, cx: &App) -> Option<Pixels> {
        self.drawn.set(true);
        let heights = cx
            .try_global::<SoftKeyboard>()
            .map(|keyboard| keyboard.heights)
            .unwrap_or_default();
        let own = px(heights.emoji_keyboard(page(window), touch_only()));
        match self.place.get() {
            Place::Open | Place::Awaiting => Some(own),
            Place::Covered => Some(cover(window)),
            Place::Gone => None,
        }
    }

    /// Puts the emoji keyboard away as its field takes the focus. Docked, its room waits for the
    /// device's keyboard.
    pub fn put_away(self: &Rc<Self>, window: &mut Window, cx: &mut App) {
        if !self.docked {
            self.place.set(Place::Gone);
            return;
        }
        self.place.set(Place::Awaiting);
        let stand = Rc::downgrade(self);
        let handed_over = cx.background_executor().timer(HANDOVER);
        window
            .spawn(cx, async move |cx| {
                handed_over.await;
                let Some(stand) = stand.upgrade() else {
                    return;
                };
                if stand.place.get() == Place::Awaiting {
                    stand.place.set(Place::Gone);
                    // The window may have closed meanwhile, with nothing left to draw.
                    let _ = cx.update(|window, _| window.refresh());
                }
            })
            .detach();
    }

    fn follow(&self, cover: Pixels) {
        match self.place.get() {
            Place::Awaiting if cover > px(0.) => self.place.set(Place::Covered),
            Place::Covered if cover == px(0.) => self.place.set(Place::Gone),
            Place::Open | Place::Awaiting | Place::Covered | Place::Gone => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HANDOVER, Stand, dismiss, foot, install};
    use crate::layout::testing::TouchOnly;
    use aspen_client_core::net::MemoryStorage;
    use gpui_kit::{
        Context, Edges, IntoElement, Pixels, Render, TestAppContext, VisualTestContext, Window,
        WindowInsets, div, px, size,
    };
    use std::rc::Rc;
    use std::time::Duration;

    struct Nothing;

    impl Render for Nothing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// The room the home indicator takes.
    const INDICATOR: Pixels = px(34.);
    const KEYBOARD: Pixels = px(300.);
    /// What the emoji keyboard takes of an 800 pixel window before a keyboard has risen.
    const UNLEARNED: Pixels = px(320.);

    struct Phone<'a>(&'a mut VisualTestContext);

    fn phone(cx: &mut TestAppContext) -> Phone<'_> {
        cx.update(|cx| install(Rc::new(MemoryStorage::default()), cx));
        let (_, cx) = cx.add_window_view(|_, _| Nothing);
        cx.simulate_resize(size(px(400.), px(800.)));
        let mut phone = Phone(cx);
        phone.covered(px(0.));
        phone
    }

    impl Phone<'_> {
        /// The device's keyboard covers `cover` of the window's foot.
        fn covered(&mut self, cover: Pixels) {
            let bottom = |bottom| Edges {
                bottom,
                ..Edges::default()
            };
            self.0.simulate_insets(WindowInsets {
                safe_area: bottom(INDICATOR),
                ime: bottom(cover),
                ..WindowInsets::default()
            });
        }

        /// What is kept clear at the window's foot, and the room of `stand` above it, as a frame
        /// finds them.
        fn drawn(&mut self, stand: &Stand) -> (Pixels, Option<Pixels>) {
            self.0
                .update(|window, cx| (foot(window, cx), stand.room(window, cx)))
        }
    }

    /// The emoji keyboard and the device's take each other's place with the box, above both, never
    /// moving: what is kept clear and the room together stay the keyboard's height.
    #[gpui_kit::test]
    fn the_two_keyboards_take_each_others_place(cx: &mut TestAppContext) {
        let _touch = TouchOnly::new();
        let mut phone = phone(cx);
        phone.covered(KEYBOARD);
        let stand = phone.0.update(|window, cx| {
            assert_eq!(foot(window, cx), KEYBOARD);
            Stand::open(true, cx)
        });
        assert_eq!(phone.drawn(&stand), (px(0.), Some(KEYBOARD)));
        phone.covered(px(0.));
        assert_eq!(phone.drawn(&stand), (px(0.), Some(KEYBOARD)));

        phone.0.update(|window, cx| stand.put_away(window, cx));
        assert!(!stand.is_open());
        assert_eq!(phone.drawn(&stand), (px(0.), Some(KEYBOARD)));
        phone.covered(KEYBOARD);
        assert_eq!(phone.drawn(&stand), (px(0.), Some(KEYBOARD)));
        // Its room is the keyboard's for as long as that is up, however long.
        phone.0.executor().advance_clock(HANDOVER * 2);
        assert_eq!(phone.drawn(&stand), (px(0.), Some(KEYBOARD)));
        phone.covered(px(0.));
        assert_eq!(phone.drawn(&stand), (INDICATOR, None));
    }

    #[gpui_kit::test]
    fn its_room_goes_where_no_keyboard_rises(cx: &mut TestAppContext) {
        let _touch = TouchOnly::new();
        let mut phone = phone(cx);
        let stand = phone.0.update(|_, cx| Stand::open(true, cx));
        assert_eq!(phone.drawn(&stand), (px(0.), Some(UNLEARNED)));
        phone.0.update(|window, cx| stand.put_away(window, cx));
        phone
            .0
            .executor()
            .advance_clock(HANDOVER - Duration::from_millis(1));
        assert_eq!(phone.drawn(&stand), (px(0.), Some(UNLEARNED)));
        phone.0.executor().advance_clock(Duration::from_millis(1));
        phone.0.run_until_parked();
        assert_eq!(phone.drawn(&stand), (INDICATOR, None));
    }

    #[gpui_kit::test]
    fn its_room_goes_at_once_where_nothing_is_typed_in(cx: &mut TestAppContext) {
        let _touch = TouchOnly::new();
        let mut phone = phone(cx);
        // Below a message being edited it has no part in what is at the window's foot.
        for (docked, under) in [(true, px(0.)), (false, INDICATOR)] {
            let stand = phone.0.update(|_, cx| Stand::open(docked, cx));
            assert_eq!(phone.drawn(&stand), (under, Some(UNLEARNED)));
            phone.0.update(dismiss);
            assert_eq!(phone.drawn(&stand), (INDICATOR, None));
        }
    }

    /// The box of a conversation left with its emoji keyboard open may outlive it on the screen.
    #[gpui_kit::test]
    fn one_no_longer_drawn_holds_no_room(cx: &mut TestAppContext) {
        let _touch = TouchOnly::new();
        let mut phone = phone(cx);
        let stand = phone.0.update(|_, cx| Stand::open(true, cx));
        assert_eq!(phone.drawn(&stand).0, px(0.));
        phone.0.update(|window, cx| {
            assert_eq!(foot(window, cx), px(0.), "the frame after it was drawn");
            assert_eq!(foot(window, cx), INDICATOR);
        });
    }
}
