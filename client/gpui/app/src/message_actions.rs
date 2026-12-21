//! A message's actions (`MessageActions.tsx`, `MessageContextMenu.tsx`): the row of buttons at
//! the corner of the message under the pointer, the menu a right click or the row's More button
//! opens, and the sheet a finger held on the message opens on a touch screen
//! (`MessageActionSheet.tsx`). All offer an action through one handler, so they never differ in
//! what it does. The row keeps to what is done often, so that it fits a narrow pane; the menu and
//! the sheet offer everything, from one list ([`actions`]), the quick reactions first and deleting
//! last, which the menu sets away from the rest.

use crate::bottom_sheet::{self, Choice};
use crate::copy_id::IdThing;
use crate::failure::say_failure;
use crate::icons::{Icon, Weight};
use crate::layout::IconButton as _;
use crate::markdown::{Clicked, OnClick, PointedLink};
use crate::named_menu::NamedDropdownMenu as _;
use crate::reactions::{finger_quick_row, open_reactions, pick_reaction, quick_row};
use crate::theme::ActiveTokens as _;
use crate::tip::Tip as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::message_actions::MessageActions;
use aspen_client_core::sync::{Echoed, Sync};
use aspen_wire::{CommunityId, MessageId};
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as Glyph, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// How large the icon of a message's action is drawn, in the row and in the sheet
/// (`ACTION_ICON`).
pub const ACTION_ICON: f32 = 24.;

/// What a message's actions are offered for.
#[derive(Debug, Clone)]
pub struct Target {
    pub message: MessageId,
    pub actions: MessageActions,
    /// Whether the channel's message box is open for the reader to write a reply in.
    pub can_reply: bool,
    /// The message's text, which Copy text copies; empty for a message without any.
    pub text: SharedString,
    /// The link to share for it, which Copy link copies.
    pub link: SharedString,
    /// The community whose emoji its reactions may be; `None` in a DM.
    pub community: Option<CommunityId>,
    /// Whether anyone has reacted to it, so that who did may be shown.
    pub has_reactions: bool,
    /// How the parent channel of the thread it is a reply in is named, `#name` or this
    /// conversation, while its author may still show it there ([`MessageActions::echo`]).
    pub echo_target: Option<String>,
}

/// What the view holding the message does: the actions that change what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chosen {
    Reply,
    Edit,
    /// Open the message's thread, or start one from it.
    Thread,
}

pub type OnChosen = Rc<dyn Fn(MessageId, Chosen, &mut Window, &mut App)>;

/// What lies under the pointer, as rows and bars report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Under {
    Row,
    Bar,
}

/// Whose actions show, from where the pointer is. A row's bar rises over the row above, so the
/// pointer on a bar is also over that row, and GPUI reports both hovered whichever is drawn on
/// top; the bar wins while the pointer is on it. Each row and bar reports entering and leaving, in
/// no order the decision depends on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    row: Option<MessageId>,
    bar: Option<MessageId>,
}

impl Pointer {
    /// The message whose actions show.
    pub fn over(&self) -> Option<MessageId> {
        self.bar.or(self.row)
    }

    /// Notes the pointer entering or leaving `message`'s row or bar, answering whether whose
    /// actions show changed.
    pub fn moved(&mut self, under: Under, message: MessageId, entered: bool) -> bool {
        let before = self.over();
        let slot = match under {
            Under::Row => &mut self.row,
            Under::Bar => &mut self.bar,
        };
        if entered {
            *slot = Some(message);
        } else if *slot == Some(message) {
            *slot = None;
        }
        self.over() != before
    }

    /// Forgets a bar that goes away without the pointer leaving it, as when its message opens for
    /// editing.
    pub fn bar_gone(&mut self) {
        self.bar = None;
    }

    /// Forgets messages no longer shown.
    pub fn retain(&mut self, shown: impl Fn(MessageId) -> bool) {
        self.row = self.row.filter(|&message| shown(message));
        self.bar = self.bar.filter(|&message| shown(message));
    }
}

/// A button of the row at a message's corner, by what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BarButton {
    React,
    Reply,
    Thread,
    Save,
    Pin,
    ViewReactions,
    Echo,
    Edit,
    /// Opens the menu, and is always last.
    More,
}

/// The buttons the row at `target`'s corner draws, in their order: never empty, since Save and
/// More are always offered.
pub fn offered(target: &Target, sync: &Sync) -> Vec<BarButton> {
    [
        (target.actions.react, BarButton::React),
        (target.can_reply, BarButton::Reply),
        (target.actions.thread, BarButton::Thread),
        (true, BarButton::Save),
        (pin_state(target, sync).is_some(), BarButton::Pin),
        (target.has_reactions, BarButton::ViewReactions),
        (target.echo_target.is_some(), BarButton::Echo),
        (target.actions.edit, BarButton::Edit),
        (true, BarButton::More),
    ]
    .into_iter()
    .filter_map(|(shown, button)| shown.then_some(button))
    .collect()
}

/// The focus of each button of one message's row of actions, kept by the view holding the
/// message rather than by the buttons, so focus can be given to a button before the row is drawn
/// (the stand-in handing it on) and given back to it after something it opened closes, though
/// the row was put away meanwhile. Each is made the first time it is asked for.
#[derive(Default)]
pub struct ActionsFocus {
    buttons: RefCell<HashMap<BarButton, FocusHandle>>,
}

impl ActionsFocus {
    /// The focus of `button`.
    pub fn of(&self, button: BarButton, cx: &App) -> FocusHandle {
        self.buttons
            .borrow_mut()
            .entry(button)
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// Whether one of the buttons has focus, drawn or not.
    pub fn holds_focus(&self, window: &Window) -> bool {
        self.buttons
            .borrow()
            .values()
            .any(|focus| focus.is_focused(window))
    }
}

/// The row of buttons at the message's corner, risen over its top edge, each taking its focus
/// from `focus`. A button opening a dialog takes focus as it is pressed, which a press does not
/// give it, so the dialog gives focus back to it on closing. Its last button opens the menu,
/// telling `on_menu` as the menu opens and closes, so the row stays while it is open. It tells
/// `on_hover` as the pointer enters and leaves it (see [`Pointer`]). It does not occlude what lies
/// beneath: occluding would hide the list holding it too, which would take the pointer on the bar
/// as the pointer leaving the list.
pub fn bar(
    target: &Target,
    on_chosen: &OnChosen,
    sync: &Sync,
    focus: &ActionsFocus,
    on_menu: impl Fn(&bool, &mut Window, &mut App) + 'static,
    on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement + ParentElement {
    let theme = cx.theme();
    let button = |id: &'static str, of: BarButton, icon: Glyph, label: String| {
        Button::new(id)
            .ghost()
            .around(icon, ACTION_ICON, 6.)
            .track_focus(&focus.of(of, cx))
            .accessibility_label(label.clone())
            .tooltip(label)
    };
    let chosen = |chosen: Chosen| {
        let (on_chosen, message) = (on_chosen.clone(), target.message);
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            on_chosen(message, chosen, window, cx)
        }
    };
    let mut on_menu = Some(on_menu);
    let buttons = offered(target, sync).into_iter().filter_map(|offered| {
        let (message, community) = (target.message, target.community);
        // `offered` names Echo only where there is a channel to echo to.
        let drawn = match offered {
            BarButton::React => {
                let (sync, opener) = (sync.clone(), focus.of(offered, cx));
                button("react", offered, Icon::Smiley.into(), tr::add_reaction())
                    .on_click(move |_, window, cx| {
                        opener.focus(window, cx);
                        pick_reaction(message, community, &sync, window, cx)
                    })
                    .into_any_element()
            }
            BarButton::Reply => button(
                "reply",
                offered,
                Icon::ArrowBendUpLeft.along_text(),
                tr::replies::reply(),
            )
            .on_click(chosen(Chosen::Reply))
            .into_any_element(),
            BarButton::Thread => button(
                "thread",
                offered,
                Icon::ChatsCircle.into(),
                tr::threads::reply_in_thread(),
            )
            .on_click(chosen(Chosen::Thread))
            .into_any_element(),
            BarButton::Save => {
                let (saved, sync) = (sync.store().is_saved(message), sync.clone());
                button("save", offered, save_glyph(saved), save_label(saved))
                    .on_click(move |_, window, cx| toggle_saved(&sync, message, window, cx))
                    .into_any_element()
            }
            BarButton::Pin => {
                let pinned = pin_state(target, sync).flatten();
                let sync = sync.clone();
                button("pin", offered, pin_glyph(pinned), pin_label(pinned))
                    .disabled(pinned.is_none())
                    .on_click(move |_, window, cx| {
                        set_pinned(&sync, message, pinned != Some(true), window, cx)
                    })
                    .into_any_element()
            }
            BarButton::ViewReactions => {
                let (sync, opener) = (sync.clone(), focus.of(offered, cx));
                button(
                    "view-reactions",
                    offered,
                    Icon::Users.into(),
                    tr::view_reactions(),
                )
                .on_click(move |_, window, cx| {
                    opener.focus(window, cx);
                    open_reactions(message, community, None, &sync, window, cx)
                })
                .into_any_element()
            }
            BarButton::Echo => {
                let parent = target.echo_target.clone()?;
                let sync = sync.clone();
                button(
                    "echo",
                    offered,
                    Icon::ArrowBendLeftUp.along_text(),
                    tr::threads::echo_to_parent(&parent),
                )
                .on_click(move |_, window, cx| echo(&sync, message, &parent, window, cx))
                .into_any_element()
            }
            BarButton::Edit => button(
                "edit",
                offered,
                Icon::PencilSimple.into(),
                tr::edit_message(),
            )
            .on_click(chosen(Chosen::Edit))
            .into_any_element(),
            BarButton::More => {
                let (menu_target, menu_chosen, menu_sync) =
                    (target.clone(), on_chosen.clone(), sync.clone());
                let more = button(
                    "more",
                    offered,
                    Icon::DotsThree.into(),
                    tr::more_message_actions(),
                )
                .named_menu(tr::message_actions_label(), move |popup, _, _| {
                    menu(popup, &menu_target, &menu_chosen, &menu_sync, None)
                });
                match on_menu.take() {
                    Some(on_menu) => more.on_open_change(on_menu).into_any_element(),
                    None => more.into_any_element(),
                }
            }
        };
        Some(drawn)
    });
    h_flex()
        .id("message-actions")
        .test_support()
        .role(Role::Group)
        .aria_label(tr::message_actions_label())
        .on_hover(on_hover)
        // A button's press goes on to what lies under it, here a picture or a link.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex_row_dir(cx)
        .absolute()
        .top(rems(-1.))
        // Clear of the list's scrollbar, which is drawn over the end of its rows.
        .inset_e(Scrollbar::width() + px(8.), cx)
        .gap_0p5()
        .p_0p5()
        .rounded_lg()
        .map(|mut bar| {
            let side = Some(BAR_BORDER.into());
            bar.style().border_widths = EdgesRefinement {
                top: side,
                right: side,
                bottom: side,
                left: side,
            };
            bar
        })
        .border_color(theme.border)
        .bg(theme.popover)
        .shadow_sm()
        .children(buttons.collect::<Vec<_>>())
}

/// The width of the border around a message's actions ([`bar`]).
pub const BAR_BORDER: Pixels = px(1.);

/// One thing the reader may do with a message, as its menu and its sheet list it, by name.
struct Action {
    /// Its place in the sheet, one to an action.
    id: &'static str,
    icon: Glyph,
    label: SharedString,
    /// Whether it cannot be pressed yet.
    waits: bool,
    /// Whether it destroys something, which sets it apart from the rest.
    destroys: bool,
    run: bottom_sheet::OnPress,
}

impl Action {
    fn new(
        id: &'static str,
        icon: impl Into<Glyph>,
        label: String,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Action {
        Action {
            id,
            icon: icon.into(),
            label: label.into(),
            waits: false,
            destroys: false,
            run: Rc::new(run),
        }
    }
}

/// Every action the reader may take with the message but reacting to it, in their order, deleting
/// it last.
fn actions(target: &Target, on_chosen: &OnChosen, sync: &Sync) -> Vec<Action> {
    let chosen = |chosen: Chosen| {
        let (on_chosen, message) = (on_chosen.clone(), target.message);
        move |window: &mut Window, cx: &mut App| on_chosen(message, chosen, window, cx)
    };
    let copy = |text: SharedString, copied: String| {
        move |window: &mut Window, cx: &mut App| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            window.push_notification(Notification::new().message(copied.clone()), cx);
        }
    };
    let (message, community) = (target.message, target.community);
    let acting = |act: fn(&Sync, MessageId, &mut Window, &mut App)| {
        let sync = sync.clone();
        move |window: &mut Window, cx: &mut App| act(&sync, message, window, cx)
    };
    let unread_from = {
        let store = sync.store();
        store
            .message(message)
            .map(|held| held.channel_id)
            .filter(|channel| target.actions.mark_unread && store.keeps_read_position(*channel))
    };
    let saved = sync.store().is_saved(message);
    let mut actions = Vec::new();
    if target.can_reply {
        actions.push(Action::new(
            "reply",
            Icon::ArrowBendUpLeft.along_text(),
            tr::replies::reply(),
            chosen(Chosen::Reply),
        ));
    }
    if target.actions.thread {
        actions.push(Action::new(
            "thread",
            Icon::ChatsCircle,
            tr::threads::reply_in_thread(),
            chosen(Chosen::Thread),
        ));
    }
    actions.push(Action::new(
        "save",
        save_glyph(saved),
        save_label(saved),
        acting(toggle_saved),
    ));
    if let Some(channel) = unread_from {
        let sync = sync.clone();
        actions.push(Action::new(
            "mark-unread",
            Icon::EnvelopeSimple,
            tr::mark_unread(),
            move |window, cx| crate::unread::mark_unread(&sync, channel, Some(message), window, cx),
        ));
    }
    if let Some(pinned) = pin_state(target, sync) {
        let sync = sync.clone();
        actions.push(Action {
            waits: pinned.is_none(),
            ..Action::new(
                "pin",
                pin_glyph(pinned),
                pin_label(pinned),
                move |window, cx| set_pinned(&sync, message, pinned != Some(true), window, cx),
            )
        });
    }
    if target.has_reactions {
        let sync = sync.clone();
        actions.push(Action::new(
            "view-reactions",
            Icon::Users,
            tr::view_reactions(),
            move |window, cx| open_reactions(message, community, None, &sync, window, cx),
        ));
    }
    if let Some(parent) = target.echo_target.clone() {
        let sync = sync.clone();
        actions.push(Action::new(
            "echo",
            Icon::ArrowBendLeftUp.along_text(),
            tr::threads::echo_to_parent(&parent),
            move |window, cx| echo(&sync, message, &parent, window, cx),
        ));
    }
    if target.actions.edit {
        actions.push(Action::new(
            "edit",
            Icon::PencilSimple,
            tr::edit_message(),
            chosen(Chosen::Edit),
        ));
    }
    if !target.text.is_empty() {
        actions.push(Action::new(
            "copy-text",
            Icon::Copy,
            tr::copy_message_text(),
            copy(target.text.clone(), tr::copied_message_text()),
        ));
    }
    actions.push(Action::new(
        "copy-link",
        Icon::Link,
        tr::reports::copy_link(),
        copy(target.link.clone(), tr::reports::copied_link()),
    ));
    if target.actions.report {
        let sync = sync.clone();
        actions.push(Action::new(
            "report",
            Icon::Flag,
            tr::reports::report_message(),
            move |window, cx| {
                crate::manage::report::open_report(
                    &sync,
                    crate::manage::report::ReportTarget::Message(message),
                    window,
                    cx,
                )
            },
        ));
    }
    if crate::copy_id::on(sync) {
        actions.push(Action::new(
            "copy-id",
            Icon::IdentificationCard,
            tr::bots::copy_id(IdThing::Message.name()),
            move |_, cx| crate::copy_id::copy(message.0, cx),
        ));
    }
    if target.actions.delete {
        actions.push(Action {
            destroys: true,
            ..Action::new(
                "delete",
                Icon::Trash,
                tr::delete_message(),
                acting(confirm_delete),
            )
        });
    }
    actions
}

/// Every action the reader may take with the message, as a menu: after its quick reactions, Open
/// link and Copy link address for `link`, the link in its text a right click landed on, opened
/// through `on_click` as a click on it would.
pub fn menu(
    popup: PopupMenu,
    target: &Target,
    on_chosen: &OnChosen,
    sync: &Sync,
    link: Option<(PointedLink, OnClick)>,
) -> PopupMenu {
    let (message, community) = (target.message, target.community);
    let (quick, picking) = (sync.clone(), sync.clone());
    let popup = popup
        .when(target.actions.react, |popup| {
            popup
                .item(
                    PopupMenuItem::element(move |_, cx| quick_row(message, community, &quick, cx))
                        .accessibility_label(tr::quick_reactions()),
                )
                .item(
                    PopupMenuItem::new(tr::add_reaction())
                        .icon(Icon::Smiley)
                        .on_click(move |_, window, cx| {
                            pick_reaction(message, community, &picking, window, cx)
                        }),
                )
                .separator()
        })
        .when_some(link, |popup, (link, on_click)| {
            let PointedLink { target, href } = link;
            let copied = href.clone();
            popup
                .item(
                    PopupMenuItem::new(tr::context_menu::open_link())
                        .icon(Icon::ArrowSquareOut)
                        .on_click(move |_, window, cx| {
                            on_click(
                                Clicked::Open {
                                    target: target.clone(),
                                    href: href.clone(),
                                },
                                window,
                                cx,
                            )
                        }),
                )
                .item(
                    PopupMenuItem::new(tr::context_menu::copy_link_address())
                        .icon(Icon::Link)
                        .on_click(move |_, window, cx| {
                            crate::files::copy_address(copied.clone(), window, cx)
                        }),
                )
                .separator()
        });
    actions(target, on_chosen, sync)
        .into_iter()
        .fold(popup, |popup, action| {
            let Action {
                id: _,
                icon,
                label,
                waits,
                destroys,
                run,
            } = action;
            let item = PopupMenuItem::new(label)
                .icon(icon)
                .disabled(waits)
                .on_click(move |_, window, cx| run(window, cx));
            if destroys {
                popup.separator().item(item.danger())
            } else {
                popup.item(item)
            }
        })
}

/// Every action the reader may take with the message, as what a touch screen's sheet holds
/// (`MessageActionSheet.tsx`): its quick reactions and Add a reaction, when it was sent, which a
/// message grouped under another shows nowhere else there, and the rest by icon and name. Each
/// puts the sheet away, and what opens something opens it in the sheet's place.
pub fn sheet(
    target: &Target,
    sent_at: &str,
    on_chosen: &OnChosen,
    sync: &Sync,
    cx: &App,
) -> Vec<AnyElement> {
    let tokens = cx.tokens();
    let choices = actions(target, on_chosen, sync).into_iter().map(|action| {
        let Action {
            id,
            icon,
            label,
            waits,
            destroys,
            run,
        } = action;
        Choice::new(id, icon, label)
            .disabled(waits)
            .danger(destroys)
            .on_press(move |window, cx| run(window, cx))
    });
    let quick = target
        .actions
        .react
        .then(|| finger_quick_row(target.message, target.community, sync, cx));
    quick
        .into_iter()
        .chain([
            div()
                .id("message-sent-at")
                .test_support()
                .flex_none()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(tokens.line)
                .text_start(cx)
                .text_xs()
                .text_color(tokens.ink_muted)
                .child(tr::sent_at(sent_at))
                .into_any_element(),
            v_flex()
                .id("message-actions-list")
                .role(Role::Group)
                .aria_label(tr::message_actions_label())
                .flex_none()
                .pt_1()
                .children(choices)
                .into_any_element(),
        ])
        .collect()
}

/// The quiet mark on a message the reader saved (`SavedMark`), which their saved messages list:
/// a filled bookmark the size of the small text beside it, named for assistive technology.
pub fn saved_mark(id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let label: SharedString = tr::saved::marker().into();
    div()
        .id(id)
        .test_support()
        .role(Role::Image)
        .named_tip(label)
        .flex_none()
        .text_color(cx.tokens().ink_faint)
        .child(save_glyph(true).size(px(12.)))
        .into_any_element()
}

/// [`saved_mark`]'s bookmark filling the room kept for it in a line of text, after the line's
/// last word (`markdown::AfterMark::Saved`), where the line names it and gives its tooltip.
pub fn saved_bookmark(id: impl Into<ElementId>, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(cx.tokens().ink_faint)
        .child(save_glyph(true).size(rems(0.75)))
        .into_any_element()
}

/// The bookmark Save message shows: filled while the message is saved.
fn save_glyph(saved: bool) -> Glyph {
    if saved {
        Glyph::new(Icon::BookmarkSimple.weight(Weight::Fill))
    } else {
        Icon::BookmarkSimple.into()
    }
}

fn save_label(saved: bool) -> String {
    if saved {
        tr::saved::unsave()
    } else {
        tr::saved::save()
    }
}

/// Saves `message` for the reader, or stops saving it (`SaveButton.tsx`).
fn toggle_saved(sync: &Sync, message: MessageId, window: &mut Window, cx: &mut App) {
    let saved = sync.store().is_saved(message);
    set_saved(sync, message, !saved, window, cx);
}

/// Saves `message` for the reader, or, without `saved`, stops saving it. A refusal, such as
/// having saved as many as the deployment keeps, is said with its reason.
pub fn set_saved(sync: &Sync, message: MessageId, saved: bool, window: &mut Window, cx: &mut App) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = sync.set_saved(message, saved).await {
                let problem = crate::failure::failure_text(&error, sync.client().base_url());
                let _ = cx.update(|window, cx| {
                    window.push_notification(
                        Notification::new().message(tr::saved::save_failed(problem)),
                        cx,
                    )
                });
            }
        })
        .detach();
}

/// Whether the message is pinned, for a reader who may pin in its channel: `Some(None)` while
/// the channel's pins are read, when Pin is offered but cannot be pressed yet. Asks for the
/// pins the first time.
fn pin_state(target: &Target, sync: &Sync) -> Option<Option<bool>> {
    if !target.actions.pin {
        return None;
    }
    let channel = sync.store().message(target.message)?.channel_id;
    let pinned = sync
        .store()
        .pins(channel)
        .map(|pins| pins.iter().any(|pin| pin.message_id == target.message));
    if pinned.is_none() {
        // Read once however many ask, the read driven by the sync; pin events keep them after.
        drop(sync.load_pins(channel));
    }
    Some(pinned)
}

fn pin_glyph(pinned: Option<bool>) -> Glyph {
    if pinned == Some(true) {
        Icon::PushPinSlash.into()
    } else {
        Icon::PushPin.into()
    }
}

fn pin_label(pinned: Option<bool>) -> String {
    if pinned == Some(true) {
        tr::pins::unpin()
    } else {
        tr::pins::pin()
    }
}

/// Pins `message` in its channel, or unpins it; a refusal is said.
pub fn set_pinned(
    sync: &Sync,
    message: MessageId,
    pinned: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = sync.set_pinned(message, pinned).await {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
}

/// Shows the thread reply `message` in its thread's parent channel, `parent` as the reader knows
/// it, saying where it went or that it could not go.
fn echo(sync: &Sync, message: MessageId, parent: &str, window: &mut Window, cx: &mut App) {
    let (sync, parent) = (sync.clone(), parent.to_owned());
    window
        .spawn(cx, async move |cx| {
            let echoed = sync.echo_reply(message).await;
            let _ = cx.update(|window, cx| match echoed {
                Ok(Echoed::Echoed(_) | Echoed::Held(_)) => window.push_notification(
                    Notification::new().message(tr::threads::echoed(&parent)),
                    cx,
                ),
                Err(error) => say_failure(&sync, &error, window, cx),
            });
        })
        .detach();
}

/// Asks before deleting the message, which cannot be undone (`DeleteMessageDialog.tsx`).
fn confirm_delete(sync: &Sync, message: MessageId, window: &mut Window, cx: &mut App) {
    let work: crate::manage::Send<()> =
        Rc::new(move |sync, ()| async move { sync.delete_message(message).await }.boxed_local());
    crate::confirm::open(
        tr::delete_message_heading().into(),
        crate::confirm::Confirm::new(
            sync,
            tr::delete_message_hint().into(),
            tr::delete().into(),
            Some(tr::deleting().into()),
            work,
        ),
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::{Pointer, Under};
    use aspen_wire::MessageId;

    fn ids() -> (MessageId, MessageId) {
        (MessageId::new(), MessageId::new())
    }

    #[test]
    fn the_bar_keeps_its_message_over_the_row_above() {
        let (above, below) = ids();
        // Reported in each order GPUI may report them, as the pointer goes from the lower row
        // onto its bar, which lies over the row above.
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]] {
            let mut pointer = Pointer::default();
            pointer.moved(Under::Row, below, true);
            let steps = [
                (Under::Bar, below, true),
                (Under::Row, below, false),
                (Under::Row, above, true),
            ];
            for step in order {
                let (under, message, entered) = steps[step];
                pointer.moved(under, message, entered);
            }
            assert_eq!(pointer.over(), Some(below), "{order:?}");
            // Leaving the bar upwards lands on the row above, which said so while the bar held.
            assert!(pointer.moved(Under::Bar, below, false));
            assert_eq!(pointer.over(), Some(above));
        }
    }

    #[test]
    fn leaving_a_row_puts_its_actions_away() {
        let (above, below) = ids();
        let mut pointer = Pointer::default();
        assert!(pointer.moved(Under::Row, above, true));
        assert!(pointer.moved(Under::Row, below, true));
        // The row left earlier says so late; the row the pointer is on keeps its actions.
        assert!(!pointer.moved(Under::Row, above, false));
        assert_eq!(pointer.over(), Some(below));
        assert!(pointer.moved(Under::Row, below, false));
        assert_eq!(pointer.over(), None);
    }

    #[test]
    fn a_bar_gone_or_a_message_removed_is_forgotten() {
        let (above, below) = ids();
        let mut pointer = Pointer::default();
        pointer.moved(Under::Row, above, true);
        pointer.moved(Under::Bar, below, true);
        pointer.bar_gone();
        assert_eq!(pointer.over(), Some(above));
        pointer.retain(|message| message != above);
        assert_eq!(pointer.over(), None);
    }
}
