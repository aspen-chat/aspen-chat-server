//! The settings search (`features/settings-search/`): a field at the head of a surface that
//! finds its settings by what they are called, what their hints say, where they live, and their
//! tags, in the language shown, matched as `aspen_client_core::settings_search` matches them.
//! While something is typed, what it finds is listed in place of the surface's content, what the
//! reader may not use marked and not to be picked. Picking one empties the field, opens its tab
//! and the dialog it lives in ([`SettingDialog`]), and once it is drawn scrolls it to the middle
//! of its scroller (gliding, unless motion is reduced), focuses the first control inside it, and
//! outlines it for [`HIGHLIGHT_HOLD`]. A newer pick, or the surface closing ([`Surface`]), gives
//! up on the one before.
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
use crate::motion::{Motion, Token};
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::settings_search::{Described, search};
use gpui_kit::base::A11yDisabledExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;
use web_time::Instant;

/// How long a setting is looked for after its tab opens: a tab whose content is read from the
/// server draws it only once the read answers.
const REVEAL_WAIT: Duration = Duration::from_secs(10);

/// How long the outline stays, whatever the animation speed: it says where the reader was taken,
/// which they need time to see. It then fades over `--motion-slow` at the reader's animation speed
/// (`Token::Slow`), and goes at once with animations off, as the TypeScript client's does.
pub const HIGHLIGHT_HOLD: Duration = Duration::from_secs(1);

/// How long a jump's scroll glides for where motion is not reduced, about as long as a browser's
/// smooth scroll takes over a screen or two.
const GLIDE: Duration = Duration::from_millis(400);

/// How often a glide moves its scroller: once a frame at 60 Hz.
const GLIDE_STEP: Duration = Duration::from_millis(16);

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
        .prefix(Icon::MagnifyingGlass.sized(16.))
        .cleanable(true)
        .text_sm()
        .h(rems(2.375))
        .max_w(rems(24.))
}

/// What the search found, in place of the surface's content: each a button that `on_pick` takes
/// the reader to, those they may not use marked and disabled; a line saying nothing matched when
/// nothing did.
pub fn results<Tab: Copy + 'static>(
    found: Vec<Found<Tab>>,
    on_pick: impl Fn(Pick<Tab>, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let tokens = *cx.tokens();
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
            let key = SharedString::from(format!("setting-go-{}", id.name()));
            let focus =
                window.use_keyed_state(key.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true));
            div()
                .id(SharedString::from(format!("setting-{}", id.name())))
                .role(Role::ListItem)
                .child(
                    v_flex()
                        .id(key)
                        .role(Role::Button)
                        .aria_label(spoken)
                        .test_support()
                        .border_1()
                        .border_color(transparent_black())
                        .when(usable, |row| {
                            row.track_focus(focus.read(cx))
                                .focus_visible(|row| row.border_color(tokens.accent))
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
                            // The mark follows the label on the side the language reads on.
                            div()
                                .flex_row_dir(cx)
                                .justify_flex_start()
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
                        .a11y_disabled(!usable),
                )
        }))
        .test_support()
        .into_any_element()
}

/// What a surface the settings search jumps within holds for as long as it is open: Settings,
/// community settings, the dashboard, and each dialog a setting lives in. A jump made in it, and
/// the outline it leaves, are given up once it closes, so a setting still waited for is never
/// gone to, nor outlined, when the surface opens again.
#[derive(Default)]
pub struct Surface(Rc<()>);

/// A jump not yet made: the setting it goes to, the scroller that holds it, the surface it is
/// made in, and when it is given up on.
struct Pending {
    to: (WindowId, Setting),
    scroll: ScrollHandle,
    surface: Weak<()>,
    until: Instant,
}

/// The jump waiting for its setting to be drawn, the setting outlined, where the scroller is being
/// taken, and each anchor's focus.
#[derive(Default)]
struct Jump {
    pending: Option<Pending>,
    outlined: Option<Outlined>,
    landing: Option<Landing>,
    /// How many jumps have arrived, so each outline's fade is its own, even one more jump to the
    /// setting already outlined, and a glide knows when a newer jump has taken over.
    arrived: u64,
    /// Each anchor's own focus, which a jump focuses to move into the setting: one per
    /// [`Setting`] at most, made as it is first drawn.
    focus: HashMap<Setting, FocusHandle>,
}

impl Jump {
    /// Whether the jump that arrived `number`th is the latest, and its surface still open.
    fn current(&self, number: u64) -> bool {
        self.outlined
            .as_ref()
            .is_some_and(|outlined| outlined.jump == number && outlined.surface.strong_count() > 0)
    }
}

/// Where a jump that arrived is taking its scroller, aimed again at each frame for as long as its
/// outline is held and the reader has not pressed, clicked, or scrolled: a tab whose parts are
/// each read from the server may draw one above the setting after it arrived, which would
/// otherwise carry it out of view, while what the reader reaches for must stay where it is.
struct Landing {
    jump: u64,
    scroll: ScrollHandle,
    /// The offset that brings the setting's middle to the scroller's, as of the latest frame.
    to: Point<Pixels>,
    /// The offset the jump last gave the scroller: once it has another, the reader scrolled it,
    /// and the jump leaves it be.
    placed: Point<Pixels>,
    /// Whether the glide is moving the scroller, which follows `to` as it goes.
    gliding: bool,
}

/// The offset of `scroll` that brings the middle of `bounds`, drawn at its offset now, to its
/// middle, as far as it goes.
fn centring(scroll: &ScrollHandle, bounds: Bounds<Pixels>) -> Point<Pixels> {
    let offset = scroll.offset();
    let moved = bounds.center().y - scroll.bounds().center().y;
    point(
        offset.x,
        (offset.y - moved).clamp(-scroll.max_offset().y, px(0.)),
    )
}

/// How far the setting may sit from where the jump aims before it is moved again: less than a
/// pixel is rounding.
const AIMED: Pixels = px(1.);

/// The setting a jump arrived at, outlined until its time is up or its surface closes.
#[derive(Clone)]
struct Outlined {
    at: (WindowId, Setting),
    jump: u64,
    surface: Weak<()>,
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

    /// Takes the reader to `setting` in the scroller `scroll` of `surface`, in this window, once
    /// it is drawn (its tab opened first by the caller), if that is within [`REVEAL_WAIT`] and
    /// `surface` is still open: its anchor scrolls it to the middle, focuses it, and outlines it
    /// for [`HIGHLIGHT_HOLD`]. A newer jump replaces this one, and takes its outline away.
    pub fn go(
        setting: Setting,
        scroll: ScrollHandle,
        surface: &Surface,
        window: &mut Window,
        cx: &mut App,
    ) {
        Reveal::install(cx);
        let mut jump = cx.global::<Reveal>().0.borrow_mut();
        jump.outlined = None;
        jump.landing = None;
        jump.pending = Some(Pending {
            to: (window.window_handle().window_id(), setting),
            scroll,
            surface: Rc::downgrade(&surface.0),
            until: Instant::now() + REVEAL_WAIT,
        });
        drop(jump);
        window.refresh();
    }

    /// The focus of `setting`'s anchor, made as it is first drawn.
    fn focus(&self, setting: Setting, cx: &App) -> FocusHandle {
        self.0
            .borrow_mut()
            .focus
            .entry(setting)
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// Makes the jump waiting for `at`, drawn at `bounds`: scrolls the middle of `bounds` to the
    /// middle of its scroller, as far as the scroller goes, gliding there unless motion is
    /// reduced; focuses the first control inside it, or the anchor itself where it holds none, so
    /// the keyboard carries on from there; and outlines it, taking the outline away after
    /// [`HIGHLIGHT_HOLD`] and its fade unless a newer jump took over or its surface closed. Until
    /// then, [`Reveal::follow`] keeps it in the middle.
    fn arrive(
        &self,
        at: (WindowId, Setting),
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut jump = self.0.borrow_mut();
        let Some(pending) = jump.pending.take_if(|pending| pending.to == at) else {
            drop(jump);
            self.follow(at, bounds, window);
            return;
        };
        if Instant::now() > pending.until || pending.surface.strong_count() == 0 {
            return;
        }
        let scroll = pending.scroll;
        let from = scroll.offset();
        let to = centring(&scroll, bounds);
        jump.arrived += 1;
        let number = jump.arrived;
        jump.outlined = Some(Outlined {
            at,
            jump: number,
            surface: pending.surface,
        });
        let motion = Motion::of(cx);
        // A glide is travel, which a device that reduces motion goes without.
        let reduced = motion.off() || motion.reduced;
        jump.landing = Some(Landing {
            jump: number,
            scroll: scroll.clone(),
            to,
            placed: if reduced { to } else { from },
            gliding: !reduced,
        });
        drop(jump);
        let focus = self.focus(at.1, cx);
        if reduced {
            scroll.set_offset(to);
        }
        let shown = HIGHLIGHT_HOLD + motion.duration(Token::Slow);
        // This frame is drawn already, with the offset it had and no outline; what follows waits
        // for it to be done, since focus moves by the order of the controls it drew, and a refresh
        // asked for while drawing is not kept.
        let reveal = self.clone();
        window
            .spawn(cx, async move |cx| {
                let _ = cx.update(|window, cx| {
                    window.focus(&focus, cx);
                    window.focus_next(cx);
                    if !focus.contains_focused(window, cx) {
                        window.focus(&focus, cx);
                        // The anchor is nothing to assistive technology, so what the reader was
                        // taken to, which holds no control they can use, is said instead.
                        crate::announce::announce(index::said_as(at.1), cx);
                    }
                    window.refresh();
                });
                // Timed on the executor's clock, as the outline's fade is drawn.
                let started = cx.background_executor().now();
                if !reduced {
                    reveal.glide(from, number, cx).await;
                }
                let spent = cx.background_executor().now() - started;
                cx.background_executor()
                    .timer(shown.saturating_sub(spent))
                    .await;
                let mut jump = reveal.0.borrow_mut();
                if jump
                    .outlined
                    .as_ref()
                    .is_some_and(|outlined| outlined.jump == number)
                {
                    jump.outlined = None;
                    jump.landing = None;
                    drop(jump);
                    let _ = cx.update(|window, _| window.refresh());
                }
            })
            .detach();
    }

    /// Keeps the setting at `at`, drawn at `bounds`, in the middle of its scroller while the jump
    /// that arrived at it holds its outline: aims the jump's landing anew, and moves the scroller
    /// there unless the glide is moving it, or the reader has scrolled it since.
    fn follow(&self, at: (WindowId, Setting), bounds: Bounds<Pixels>, window: &mut Window) {
        let mut jump = self.0.borrow_mut();
        let Some(number) = jump
            .outlined
            .as_ref()
            .filter(|outlined| outlined.at == at)
            .map(|outlined| outlined.jump)
        else {
            return;
        };
        if !jump.current(number) {
            return;
        }
        let Some(landing) = jump
            .landing
            .as_mut()
            .filter(|landing| landing.jump == number)
        else {
            return;
        };
        if landing.scroll.offset() != landing.placed {
            jump.landing = None;
            return;
        }
        landing.to = centring(&landing.scroll, bounds);
        if landing.gliding || (landing.to.y - landing.placed.y).abs() < AIMED {
            return;
        }
        landing.scroll.set_offset(landing.to);
        landing.placed = landing.to;
        // Drawn already with the offset it had; a refresh asked for while drawing is not kept.
        window.on_next_frame(|window, _| window.refresh());
    }

    /// Gives up the landing, so the scroller stays where it is: the reader pressed, clicked, or
    /// scrolled.
    fn let_go(&self) {
        self.0.borrow_mut().landing = None;
    }

    /// Lets the landing go at the reader's first click or scroll anywhere in the window, while
    /// the setting `at` has one; a press is caught by its anchor, which holds the focus the jump
    /// gave.
    fn let_go_on_input(&self, at: (WindowId, Setting), window: &mut Window) {
        let jump = self.0.borrow();
        let landed_here = jump.outlined.as_ref().is_some_and(|outlined| {
            outlined.at == at
                && jump
                    .landing
                    .as_ref()
                    .is_some_and(|landing| landing.jump == outlined.jump)
        });
        drop(jump);
        if !landed_here {
            return;
        }
        let reveal = self.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                reveal.let_go();
            }
        });
        let reveal = self.clone();
        window.on_mouse_event(move |_: &ScrollEvent, phase, _, _| {
            if phase == DispatchPhase::Capture {
                reveal.let_go();
            }
        });
    }

    /// Scrolls the landing of the jump that arrived `number`th from `from` to where it aims, which
    /// [`Reveal::follow`] keeps up to date, over [`GLIDE`], as a browser's smooth scroll does,
    /// unless a newer jump overtakes it, its surface closes, or the reader scrolls it themselves
    /// meanwhile.
    async fn glide(&self, from: Point<Pixels>, number: u64, cx: &mut AsyncWindowContext) {
        let started = cx.background_executor().now();
        loop {
            cx.background_executor().timer(GLIDE_STEP).await;
            let spent = cx.background_executor().now() - started;
            let through = (spent.as_secs_f32() / GLIDE.as_secs_f32()).min(1.);
            let mut jump = self.0.borrow_mut();
            if !jump.current(number) {
                return;
            }
            let Some(landing) = jump
                .landing
                .as_mut()
                .filter(|landing| landing.jump == number)
            else {
                return;
            };
            if landing.scroll.offset() != landing.placed {
                jump.landing = None;
                return;
            }
            let placed = point(
                from.x,
                from.y + (landing.to.y - from.y) * ease_in_out(through),
            );
            landing.scroll.set_offset(placed);
            landing.placed = placed;
            landing.gliding = through < 1.;
            drop(jump);
            if cx.update(|window, _| window.refresh()).is_err() || through >= 1. {
                return;
            }
        }
    }
}

/// `child`, the control or section `setting` names, which makes the jump waiting for it as it is
/// drawn, and is outlined in the accent colour while the jump has just brought the reader to it,
/// the outline fading once [`HIGHLIGHT_HOLD`] is up (`[data-setting-highlight="fading"]`). The
/// outline lies over its edge, so it moves nothing. It holds a focus of its own that is no tab
/// stop, which the jump focuses to move on to the first control inside it.
pub fn anchor(setting: Setting, child: impl IntoElement, cx: &App) -> AnyElement {
    let reveal = cx.try_global::<Reveal>().cloned();
    let outlined = reveal.as_ref().and_then(|reveal| {
        reveal
            .0
            .borrow()
            .outlined
            .clone()
            .filter(|outlined| outlined.at.1 == setting && outlined.surface.strong_count() > 0)
    });
    let accent = cx.tokens().accent;
    div()
        .relative()
        .when_some(reveal.clone(), |anchored, reveal| {
            anchored
                .track_focus(&reveal.focus(setting, cx))
                .capture_key_down(move |_, _, _| reveal.let_go())
        })
        .child(child)
        .children(reveal.map(|reveal| {
            let listening = reveal.clone();
            canvas(
                move |bounds, window, cx| {
                    let at = (window.window_handle().window_id(), setting);
                    reveal.arrive(at, bounds, window, cx);
                },
                move |_, _, window, _| {
                    let at = (window.window_handle().window_id(), setting);
                    listening.let_go_on_input(at, window);
                },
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
            let motion = Motion::of(cx);
            if motion.off() {
                return anchored.child(outline);
            }
            // GPUI stretches the whole animation by the reader's speed, and the hold is a second
            // at any speed, so it is written as what that stretch makes a second of.
            let hold = HIGHLIGHT_HOLD.div_f32(motion.scale());
            let whole = hold + Token::Slow.written();
            let held = hold.as_secs_f32() / whole.as_secs_f32();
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
