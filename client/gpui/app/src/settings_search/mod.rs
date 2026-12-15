//! The settings search (`features/settings-search/`): a field at the head of a surface that
//! finds its settings by what they are called, what their hints say, where they live, and their
//! tags, in the language shown, matched as `aspen_client_core::settings_search` matches them.
//! While something is typed, what it finds is listed in place of the surface's content, what the
//! reader may not use marked and not to be picked. Picking one empties the field, opens its tab
//! and the dialog it lives in ([`SettingDialog`]), and once it is drawn scrolls it to the middle
//! of its scroller and outlines it for [`HIGHLIGHT_HOLD`].
//!
//! Each surface has an index of its own ([`index`]), and every entry is drawn somewhere as an
//! [`anchor`]: the element the search goes to. To add a setting to a surface's search, add a
//! variant to [`Setting`], an entry naming it to the surface's index, and wrap the control in
//! `anchor(Setting::…, control, cx)`; `every_setting_is_indexed_and_anchored_once` fails until
//! all three are there, and on an anchor written twice. `scripts/check_lockstep.py
//! settings-search-ids` fails on a [`Setting`] whose id the TypeScript client's indexes lack.

pub mod index;

pub use index::Setting;

use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::settings_search::{Described, search};
use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Icon as Glyph, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long a setting is looked for after its tab opens: a tab whose content is read from the
/// server draws it only once the read answers.
const REVEAL_WAIT: Duration = Duration::from_secs(10);

/// How long the outline stays, whatever the animation speed: it says where the reader was taken,
/// which they need time to see.
pub const HIGHLIGHT_HOLD: Duration = Duration::from_secs(1);

/// How long the outline then fades over (`--motion-slow`), unless motion is reduced, when it goes
/// at once, as the TypeScript client's goes with animations off.
const HIGHLIGHT_FADE: Duration = Duration::from_millis(270);

/// Whether the reader may use a setting the search found. Either refusal is listed, marked, and
/// cannot be picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// A permission they lack keeps it from them.
    Denied,
    /// This device, deployment, or account does not offer it.
    Unavailable,
}

/// `Denied` unless `allowed`.
pub fn allowed_if(allowed: bool) -> Availability {
    if allowed {
        Availability::Available
    } else {
        Availability::Denied
    }
}

/// `Unavailable` unless `offered`.
pub fn offered_if(offered: bool) -> Availability {
    if offered {
        Availability::Available
    } else {
        Availability::Unavailable
    }
}

/// A dialog a setting lives in, which picking it opens before the setting is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingDialog {
    /// Sign-in and security (`security::open`).
    Security,
    /// Email (`email::open`).
    Email,
}

/// One thing a surface's search finds: a control, a section, or a tab, in a surface where
/// `Context` decides what the reader may use and `Tab` names its tabs.
pub struct Entry<Context: 'static, Tab: 'static> {
    pub id: Setting,
    /// What it is called, in the words its control shows.
    pub label: fn() -> String,
    pub hint: Option<fn() -> String>,
    /// Where it lives, outermost first, shown beside it and searched.
    pub place: fn() -> Vec<String>,
    /// Other words people may look for it by, a catalogue string of its own.
    pub tags: Option<fn() -> String>,
    /// The tab it is on, which picking it opens first.
    pub tab: Option<Tab>,
    /// The dialog it is in, which picking it opens next.
    pub dialog: Option<SettingDialog>,
    /// Whether the reader may use it; available when `None`.
    pub availability: Option<fn(&Context) -> Availability>,
}

/// An entry the search found, as it is listed.
pub struct Found<Tab> {
    pub label: String,
    pub place: Vec<String>,
    pub availability: Availability,
    pub pick: Pick<Tab>,
}

/// Where picking an entry takes the reader: the tab and the dialog to open, and the setting to
/// look for in them.
#[derive(Debug, Clone, Copy)]
pub struct Pick<Tab> {
    pub setting: Setting,
    pub tab: Option<Tab>,
    pub dialog: Option<SettingDialog>,
}

/// What of `entries` `query` finds, in the language shown, as `context` allows them.
pub fn find<Context, Tab: Copy>(
    entries: &[Entry<Context, Tab>],
    query: &str,
    context: &Context,
) -> Vec<Found<Tab>> {
    let described: Vec<Described> = entries
        .iter()
        .map(|entry| Described {
            label: (entry.label)(),
            hint: entry.hint.map(|hint| hint()),
            place: (entry.place)(),
            tags: entry.tags.map(|tags| tags()),
        })
        .collect();
    let found = search(&described, query, &i18n::shown().locale);
    let mut described: Vec<Option<Described>> = described.into_iter().map(Some).collect();
    found
        .into_iter()
        .filter_map(|at| {
            let entry = &entries[at];
            let Described { label, place, .. } = described[at].take()?;
            Some(Found {
                label,
                place,
                availability: entry
                    .availability
                    .map_or(Availability::Available, |of| of(context)),
                pick: Pick {
                    setting: entry.id,
                    tab: entry.tab,
                    dialog: entry.dialog,
                },
            })
        })
        .collect()
}

/// The field the search is typed in.
pub fn field(input: &Entity<InputState>) -> impl IntoElement {
    Input::new(input)
        .aria_label(tr::setting_search::label())
        .prefix(Glyph::new(Icon::MagnifyingGlass).small())
        .cleanable(true)
}

/// What the search found, in place of the surface's content: each a button that `on_pick` takes
/// the reader to, those they may not use marked and disabled; a line saying nothing matched when
/// nothing did.
pub fn results<Tab: Copy + 'static>(
    found: Vec<Found<Tab>>,
    on_pick: impl Fn(Pick<Tab>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    if found.is_empty() {
        return div()
            .id("setting-search-none")
            .role(Role::Status)
            .aria_label(tr::setting_search::none())
            .text_sm()
            .text_color(tokens.ink_muted)
            .child(tr::setting_search::none())
            .test_support()
            .into_any_element();
    }
    let on_pick = Rc::new(on_pick);
    v_flex()
        .id("setting-search-results")
        .role(Role::List)
        .gap_0p5()
        .children(found.into_iter().map(|found| {
            let mark = match found.availability {
                Availability::Available => None,
                Availability::Denied => Some(tr::setting_search::access_denied()),
                Availability::Unavailable => Some(tr::setting_search::unavailable()),
            };
            let place = found.place.join(" · ");
            let spoken = [Some(found.label.clone()), mark.clone(), Some(place.clone())]
                .into_iter()
                .flatten()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let usable = mark.is_none();
            let (on_pick, pick) = (on_pick.clone(), found.pick);
            let id = pick.setting;
            div()
                .id(SharedString::from(format!("setting-{}", id.name())))
                .role(Role::ListItem)
                .child(
                    v_flex()
                        .id(SharedString::from(format!("setting-go-{}", id.name())))
                        .role(Role::Button)
                        .aria_label(spoken)
                        .when(usable, |row| {
                            row.tab_index(0)
                                .cursor_pointer()
                                .hover(|row| row.bg(tokens.surface_hover))
                                .on_click(move |_, window, cx| on_pick(pick, window, cx))
                        })
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_sm()
                        .when(!usable, |row| row.text_color(tokens.ink_muted))
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_baseline()
                                .child(found.label)
                                .children(mark.map(|mark| {
                                    div().text_xs().text_color(tokens.ink_muted).child(mark)
                                })),
                        )
                        .when(!place.is_empty(), |row| {
                            row.child(div().text_xs().text_color(tokens.ink_muted).child(place))
                        })
                        .test_support()
                        .a11y_disabled(!usable),
                )
        }))
        .test_support()
        .into_any_element()
}

/// A jump not yet made: the setting it goes to, the scroller that holds it, and when it is given
/// up on.
struct Pending {
    to: (WindowId, Setting),
    scroll: ScrollHandle,
    until: Instant,
}

/// The jump waiting for its setting to be drawn, and the setting outlined.
#[derive(Default)]
struct Jump {
    pending: Option<Pending>,
    outlined: Option<Outlined>,
    /// How many jumps have arrived, so each outline's fade is its own, even one more jump to the
    /// setting already outlined.
    arrived: u64,
}

/// The setting a jump arrived at, outlined until its time is up.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Outlined {
    at: (WindowId, Setting),
    jump: u64,
}

/// The settings search's jump, which an anchor makes as it is drawn.
#[derive(Default, Clone)]
pub struct Reveal(Rc<RefCell<Jump>>);

impl Global for Reveal {}

impl Reveal {
    /// Makes sure anchors can see a jump: called as a surface opens.
    pub fn install(cx: &mut App) {
        cx.default_global::<Reveal>();
    }

    /// Takes the reader to `setting` in the scroller `scroll`, in this window, once it is drawn
    /// (its tab opened first by the caller), if that is within [`REVEAL_WAIT`]: its anchor
    /// scrolls it to the middle and outlines it for [`HIGHLIGHT_HOLD`]. A newer jump replaces
    /// this one.
    pub fn go(setting: Setting, scroll: ScrollHandle, window: &mut Window, cx: &mut App) {
        Reveal::install(cx);
        let mut jump = cx.global::<Reveal>().0.borrow_mut();
        jump.outlined = None;
        jump.pending = Some(Pending {
            to: (window.window_handle().window_id(), setting),
            scroll,
            until: Instant::now() + REVEAL_WAIT,
        });
        drop(jump);
        window.refresh();
    }

    /// Makes the jump waiting for `at`, drawn at `bounds`: scrolls the middle of `bounds` to the
    /// middle of its scroller, as far as the scroller goes, outlines it, and takes the outline
    /// away after [`HIGHLIGHT_HOLD`] and its fade unless a newer jump outlined another.
    fn arrive(
        &self,
        at: (WindowId, Setting),
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let mut jump = self.0.borrow_mut();
        let Some(pending) = jump.pending.take_if(|pending| pending.to == at) else {
            return;
        };
        if Instant::now() > pending.until {
            return;
        }
        let scroll = pending.scroll;
        let offset = scroll.offset();
        let moved = bounds.center().y - scroll.bounds().center().y;
        let lowest = -scroll.max_offset().y;
        scroll.set_offset(point(offset.x, (offset.y - moved).clamp(lowest, px(0.))));
        jump.arrived += 1;
        let outlined = Outlined {
            at,
            jump: jump.arrived,
        };
        jump.outlined = Some(outlined);
        drop(jump);
        let shown = if cx.reduce_motion() {
            HIGHLIGHT_HOLD
        } else {
            HIGHLIGHT_HOLD + HIGHLIGHT_FADE
        };
        // Drawn already with the offset it had: the next frame draws the new one, and the
        // outline. A refresh asked for while drawing is not kept.
        window.on_next_frame(|window, _| window.refresh());
        let reveal = self.clone();
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(shown).await;
                let mut jump = reveal.0.borrow_mut();
                if jump.outlined == Some(outlined) {
                    jump.outlined = None;
                    drop(jump);
                    let _ = cx.update(|window, _| window.refresh());
                }
            })
            .detach();
    }
}

/// `child`, the control or section `setting` names, which makes the jump waiting for it as it is
/// drawn, and is outlined in the accent colour while the jump has just brought the reader to it,
/// the outline fading once [`HIGHLIGHT_HOLD`] is up (`[data-setting-highlight="fading"]`). The
/// outline lies over its edge, so it moves nothing.
pub fn anchor(setting: Setting, child: impl IntoElement, cx: &App) -> AnyElement {
    let reveal = cx.try_global::<Reveal>().cloned();
    let outlined = reveal.as_ref().and_then(|reveal| {
        reveal
            .0
            .borrow()
            .outlined
            .filter(|outlined| outlined.at.1 == setting)
    });
    let accent = cx.tokens().accent;
    div()
        .relative()
        .child(child)
        .children(reveal.map(|reveal| {
            canvas(
                move |bounds, window, cx| {
                    let at = (window.window_handle().window_id(), setting);
                    reveal.arrive(at, bounds, window, cx);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        }))
        .when_some(outlined, |anchored, outlined| {
            let outline = div()
                .id("setting-outline")
                .test_support()
                .absolute()
                .top(px(-3.))
                .bottom(px(-3.))
                .left(px(-3.))
                .right(px(-3.))
                .rounded_lg()
                .border_2()
                .border_color(accent);
            if cx.reduce_motion() {
                return anchored.child(outline);
            }
            let whole = HIGHLIGHT_HOLD + HIGHLIGHT_FADE;
            let held = HIGHLIGHT_HOLD.as_secs_f32() / whole.as_secs_f32();
            anchored.child(outline.with_animation(
                SharedString::from(format!("setting-outline-{}", outlined.jump)),
                Animation::new(whole),
                move |outline, delta| {
                    let fading = ((delta - held) / (1. - held)).clamp(0., 1.);
                    // `--motion-ease-in` starts slowly and ends at speed, as a square does.
                    outline.border_color(accent.opacity(1. - quadratic(fading)))
                },
            ))
        })
        .into_any_element()
}
