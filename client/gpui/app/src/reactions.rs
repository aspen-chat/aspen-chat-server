//! Reactions (`Reactions.tsx`, `MessageActionSheet.tsx`'s quick reactions): the chips under a
//! message, most popular first, at most `VISIBLE_REACTIONS`, then a chip counting the rest, and,
//! where the reader may react, one that adds a reaction. A chip shows the emoji and how many
//! reacted with it, names who in its tooltip, and adds or takes back the reader's own reaction
//! when pressed; a right click on it, or a finger held on it, shows everyone who reacted with it, as
//! the count of the rest shows everyone who reacted at all ([`open_reactions`]). A custom emoji shows its picture.
//!
//! The quick reactions ([`quick_row`]) are the reader's most used emoji topped up with the
//! defaults, each a toggle of their reaction, then the button that opens the picker.
//!
//! [`pick_reaction`] opens the emoji picker (`emoji_picker`) for a message, from every control
//! that adds a reaction, and reacts with what is picked.

use crate::avatar::{AvatarSize, avatar};
use crate::custom_emoji::{Glyph, TEXT_BOX};
use crate::dialogs::{self, Enter, LargeDialog as _};
use crate::emoji_picker::{
    self, EmojiPicker, POPOVER_HEIGHT, POPOVER_WIDTH, PickedEmoji, Placement,
};
use crate::failure::{failure_text, say_failure};
use crate::fonts;
use crate::hold::{self, Hold};
use crate::icons::Icon;
use crate::layout::{FINGER_BUTTON, IconButton as _, medium_window, touch_only};
use crate::manage::colors::name_color;
use crate::message_actions::ACTION_ICON;
use crate::message_text::MessageText;
use crate::motion::Pops;
use crate::person_chip::on_the_way;
use crate::sideways::controls;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::emoji::custom_id_of;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::shown_name;
use aspen_client_core::quick_reactions::{QUICK_REACTIONS, quick_reactions};
use aspen_client_core::store::{EmojiReactions, Reactions, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CommunityId, CustomEmojiId, MessageId, UserId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Selectable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The size of a chip's count in rems, before the message's size scales it (`text_sm`).
const CHIP_TEXT: f32 = 0.875;
/// How much larger than its count a chip's emoji is drawn (`EmojiKey`'s `1.5em`).
const CHIP_EMOJI: f32 = 1.5;
/// How tall a chip is in rems, until the message's size draws an emoji with no room left around it:
/// the emoji, 4 px above and below it, and the chip's border.
const CHIP_HEIGHT: f32 = 1.9375;
/// How tall the emoji face's pictures are, of the size they are set at, at most.
const EMOJI_EXTENT: f32 = 1.2;
/// The least room above and below a chip's emoji together, in rems: a chip cuts off what reaches
/// past it.
const CHIP_ROOM: f32 = 0.35;

/// How many emoji show as chips under a message; the rest are counted in a "+N" chip.
const VISIBLE_REACTIONS: usize = 20;

/// What the chips of one message read and act through.
pub struct Chips<'a> {
    pub message: MessageId,
    pub store: &'a RecordStore,
    /// The community whose nicknames and emoji the reactions are named by; `None` in a DM.
    pub community: Option<CommunityId>,
    /// Whether the reader may add reactions here; without it they may only take theirs back.
    pub can_react: bool,
    pub sync: &'a Sync,
    /// Whether the deployment's files may be read over plain HTTP (`media_url`).
    pub loopback: bool,
    /// The size the message is drawn at, which its chips' text follows.
    pub text: MessageText,
}

impl Chips<'_> {
    /// The chips of the message's reactions, taking no room when it has none. A chip added
    /// while the message is drawn pops in, and its count pops each time it grows
    /// (`Reactions.tsx`'s `fresh` and `useGrowthKey`).
    pub fn draw(&self, cx: &App) -> AnyElement {
        let mut pops = Pops::default();
        let strip = self
            .store
            .reactions(self.message)
            .filter(|reactions| !reactions.is_empty())
            .map(|reactions| self.strip(reactions, &mut pops, cx));
        pops.watch("reactions-seen", strip).into_any_element()
    }

    fn strip(&self, reactions: &Reactions, pops: &mut Pops, cx: &App) -> AnyElement {
        let (message, community, sync) = (self.message, self.community, self.sync.clone());
        // Most popular first; a stable sort keeps equally popular ones in the order first used.
        let mut entries: Vec<(&String, &EmojiReactions)> = reactions.iter().collect();
        entries.sort_by_key(|(_, reactions)| std::cmp::Reverse(reactions.count));
        let hidden = entries.len().saturating_sub(VISIBLE_REACTIONS);
        let chips = entries
            .into_iter()
            .take(VISIBLE_REACTIONS)
            .enumerate()
            .map(|(at, (emoji, reactions))| self.chip(at, emoji, reactions, pops, cx));
        let mut items: Vec<AnyElement> = chips.collect();
        let (raised, muted) = (cx.tokens().surface_raised, cx.tokens().ink_muted);
        if hidden > 0 {
            let more = tr::more_reactions(hidden as u64);
            let sync = sync.clone();
            items.push(
                Button::new("more-reactions")
                    .outline()
                    .compact()
                    .h(self.chip_height())
                    .rounded(px(999.))
                    .bg(raised)
                    .label(format!("+{hidden}"))
                    .accessibility_label(more.clone())
                    .tooltip(more)
                    .on_click(move |_, window, cx| {
                        open_reactions(message, community, None, &sync, window, cx)
                    })
                    .into_any_element(),
            );
        }
        if self.can_react {
            items.push(
                Button::new("add-reaction")
                    .outline()
                    .compact()
                    .rounded(px(999.))
                    .h(self.chip_height())
                    .bg(raised)
                    .text_color(muted)
                    .icon(gpui_kit::component::Icon::new(Icon::Smiley).size(self.emoji_side()))
                    .accessibility_label(tr::add_reaction())
                    .tooltip(tr::add_reaction())
                    .on_click(move |_, window, cx| {
                        pick_reaction(message, community, &sync, window, cx)
                    })
                    .into_any_element(),
            );
        }
        h_flex()
            .id("reactions")
            .role(Role::List)
            .aria_label(tr::reactions_label())
            .flex_wrap()
            .gap_1()
            .mt_1()
            .children(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(at, chip)| spoken::item(at, chip)),
            )
            .into_any_element()
    }

    /// How large a chip's emoji is drawn, and the icon of the chip that adds one.
    fn emoji_side(&self) -> Rems {
        self.text.sized(rems(CHIP_TEXT * CHIP_EMOJI))
    }

    fn chip_height(&self) -> Rems {
        rems(CHIP_HEIGHT.max(self.emoji_side().0 * EMOJI_EXTENT + CHIP_ROOM))
    }

    fn chip(
        &self,
        at: usize,
        emoji: &str,
        reactions: &EmojiReactions,
        pops: &mut Pops,
        cx: &App,
    ) -> AnyElement {
        let store = self.store;
        let arrived = pops.arrival(format!("chip:{emoji}"));
        let counted = pops.count(
            format!("count:{emoji}"),
            u64::try_from(reactions.count).unwrap_or(0),
        );
        let glyph = custom_id_of(emoji)
            .map(|id| Glyph::of(id, self.community, store, self.sync, self.loopback));
        let named = match &glyph {
            None => emoji.to_owned(),
            Some(glyph) => glyph.spoken(),
        };
        // An emoji is drawn half again as large as the count beside it (`EmojiKey`), whose size
        // is `text_sm` as the message's size scales it: a glyph as text, which is scaled as the
        // count is, set solid, and a custom emoji's picture in a box as tall as that comes to.
        let size = rems(CHIP_TEXT * CHIP_EMOJI);
        let tall = self.emoji_side();
        let shown = match &glyph {
            None => div()
                .font(fonts::emoji_unscaled(cx))
                .text_size(size)
                .line_height(relative(1.))
                .child(named.clone())
                .into_any_element(),
            Some(glyph) => div()
                .flex_none()
                .size(tall)
                .child(glyph.draw(cx))
                .into_any_element(),
        };
        let shown = div()
            .id(("reaction-emoji", at))
            .flex_none()
            .test_support()
            .child(shown);
        let names = reactions
            .users
            .iter()
            .map(|user| {
                self.community
                    .and_then(|community| store.nickname(community, *user))
                    .map(str::to_owned)
                    .or_else(|| store.user(*user).map(|user| shown_name(user).to_owned()))
                    .unwrap_or_else(tr::unknown_user)
            })
            .collect::<Vec<_>>();
        let more = i64::from(reactions.count) - names.len() as i64;
        let names = names.join(", ");
        let who = if more > 0 {
            tr::reacted_by_more(names, more, &named)
        } else {
            tr::reacted_by(names, &named)
        };
        let label = if reactions.me {
            tr::you_reacted_with(&named)
        } else {
            tr::react_with(&named)
        };
        let (message, mine, sync, emoji) = (
            self.message,
            reactions.me,
            self.sync.clone(),
            emoji.to_owned(),
        );
        let (who_sync, who_emoji, community) = (sync.clone(), emoji.clone(), self.community);
        // The reader's own reaction is marked by a darker outline alone, in the chips' neutral
        // colours, so a message's reactions never outshine it (`Reactions.tsx`).
        let tokens = cx.tokens();
        let chip = Button::new(("reaction", at))
            .outline()
            .compact()
            .h(self.chip_height())
            .rounded(px(999.))
            .bg(tokens.surface_raised)
            .border_color(if mine { tokens.ink_faint } else { tokens.line })
            .toggled(mine)
            .disabled(!mine && !self.can_react)
            .accessibility_label(label)
            .tooltip(who)
            .child(
                h_flex().gap_1().child(shown).child(
                    counted.draw(
                        div()
                            .id(("reaction-count", at))
                            .test_support()
                            .child(reactions.count.to_string()),
                    ),
                ),
            )
            .on_click(move |_, window, cx| {
                toggle_reaction(&sync, message, emoji.clone(), mine, window, cx)
            });
        // A right click, or a finger held on it, shows who reacted rather than the message's
        // actions.
        let show_who = Rc::new(move |window: &mut Window, cx: &mut App| {
            let emoji = Some(who_emoji.clone());
            open_reactions(message, community, emoji, &who_sync, window, cx)
        });
        let held = show_who.clone();
        let chip = div()
            .id(("reaction-chip", at))
            .relative()
            .child(hold::listening(Hold {
                began: |_: &mut Window, _: &mut App| {},
                held: move |window: &mut Window, cx: &mut App| held(window, cx),
            }))
            .child(chip)
            .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                cx.stop_propagation();
                show_who(window, cx)
            });
        arrived.draw(chip).into_any_element()
    }
}

/// The emoji a reaction is, as drawn at the size a chip takes, and as it is said.
fn emoji_key(
    emoji: &str,
    community: Option<CommunityId>,
    store: &RecordStore,
    sync: &Sync,
    cx: &App,
) -> (AnyElement, String) {
    match custom_id_of(emoji) {
        None => (
            div()
                .font(fonts::emoji_unscaled(cx))
                .child(emoji.to_owned())
                .into_any_element(),
            emoji.to_owned(),
        ),
        Some(id) => {
            let glyph = Glyph::of(
                id,
                community,
                store,
                sync,
                sync.client().loopback_plain_text(),
            );
            let spoken = glyph.spoken();
            (
                div()
                    .flex_none()
                    .size(rems(TEXT_BOX))
                    .child(glyph.draw(cx))
                    .into_any_element(),
                spoken,
            )
        }
    }
}

/// Reacts to `message` with `emoji`, or takes the reader's reaction back when `mine`, saying so
/// when the deployment refuses.
fn toggle_reaction(
    sync: &Sync,
    message: MessageId,
    emoji: String,
    mine: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let sync = sync.clone();
    window
        .spawn(cx, async move |cx| {
            let done = if mine {
                sync.remove_reaction(message, emoji).await
            } else {
                sync.add_reaction(message, emoji).await
            };
            if let Err(error) = done {
                let _ = cx.update(|window, cx| say_failure(&sync, &error, window, cx));
            }
        })
        .detach();
}

/// How large the quick reactions are drawn (`QuickReactions`' `compact`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickSize {
    /// For a pointer, in a message's menu.
    Pointer,
    /// For a finger, in a message's sheet, which pressing one puts away.
    Finger,
}

/// How wide a button for a finger is, and one for a pointer.
const FINGER: Pixels = px(48.);
const POINTED: Pixels = px(32.);

/// The quick reactions to `message`, the reader's most used emoji where it is topped up with
/// the defaults, each a toggle of their reaction; until the reader's most used are read, the room
/// they will take.
fn quick_buttons(
    message: MessageId,
    community: Option<CommunityId>,
    sync: &Sync,
    size: QuickSize,
    cx: &App,
) -> Vec<AnyElement> {
    let store = sync.store();
    let frequent = store.frequent_emoji(community);
    if frequent.is_none_or(|entry| entry.stale) {
        // The read runs on its own; the store tells the view holding this when it lands.
        drop(sync.load_frequent_emoji(community));
    }
    let Some(frequent) = frequent else {
        let row = waiting::loading("quick-reactions-loading").flex_row();
        let (row, room) = match size {
            QuickSize::Pointer => (row.gap_0p5(), POINTED),
            QuickSize::Finger => (
                row.flex_row_dir(cx).flex_1().justify_between().gap_2(),
                FINGER,
            ),
        };
        return vec![
            row.children(
                (0..QUICK_REACTIONS)
                    .map(|_| waiting::skeleton().size(room).flex_none().rounded_full()),
            )
            .into_any_element(),
        ];
    };
    let usable: HashSet<CustomEmojiId> = community
        .map(|community| {
            store
                .custom_emoji(community)
                .into_iter()
                .map(|emoji| emoji.id)
                .collect()
        })
        .unwrap_or_default();
    let mine = store.reactions(message);
    quick_reactions(&frequent.emoji, &usable)
        .into_iter()
        .enumerate()
        .map(|(at, emoji)| {
            let reacted = mine
                .and_then(|reactions| reactions.get(&emoji))
                .is_some_and(|reactions| reactions.me);
            let (shown, spoken) = emoji_key(&emoji, community, &store, sync, cx);
            let sync = sync.clone();
            let id = ("quick-reaction", at);
            // Half again as large as the text beside it would be (`EmojiKey`'s `1.5em`): the
            // sheet's, or a menu's small text.
            let (across, emoji_size) = match size {
                QuickSize::Pointer => (POINTED, 0.75 * CHIP_EMOJI),
                QuickSize::Finger => (FINGER, CHIP_EMOJI),
            };
            round_button(id, across, cx)
                .toggled(reacted)
                .when(reacted, |button| button.border_color(cx.tokens().ink_faint))
                // A button sets the size of what it holds.
                .child(div().text_size(rems(emoji_size)).child(shown))
                .accessibility_label(if reacted {
                    tr::you_reacted_with(&spoken)
                } else {
                    tr::react_with(&spoken)
                })
                .on_click(move |_, window, cx| {
                    match size {
                        // The menu it is in closes itself.
                        QuickSize::Pointer => {}
                        QuickSize::Finger => window.close_dialog(cx),
                    }
                    toggle_reaction(&sync, message, emoji.clone(), reacted, window, cx)
                })
                .into_any_element()
        })
        .collect()
}

/// The quick reactions to `message`, then the button that opens the picker, as a message's menu
/// offers them first; the menu closes as one is pressed.
pub fn quick_row(
    message: MessageId,
    community: Option<CommunityId>,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let picking = sync.clone();
    h_flex()
        .id("quick-reactions")
        .role(Role::Group)
        .aria_label(tr::quick_reactions())
        .items_center()
        .justify_between()
        .gap_0p5()
        .px_1()
        .pt_0p5()
        .pb_1p5()
        .children(quick_buttons(
            message,
            community,
            sync,
            QuickSize::Pointer,
            cx,
        ))
        .child(
            round_button("quick-add-reaction", POINTED, cx)
                .icon(Icon::Smiley.sized(18.))
                .accessibility_label(tr::add_reaction())
                .tooltip(tr::add_reaction())
                .on_click(move |_, window, cx| {
                    // Opened once the menu it is in has closed.
                    let picking = picking.clone();
                    window.defer(cx, move |window, cx| {
                        pick_reaction(message, community, &picking, window, cx)
                    })
                }),
        )
        .into_any_element()
}

/// [`quick_row`], as a touch screen's sheet of the message's actions draws it: each a finger's
/// size, spread over the sheet's width. Pressing one puts the sheet away.
pub fn finger_quick_row(
    message: MessageId,
    community: Option<CommunityId>,
    sync: &Sync,
    cx: &App,
) -> AnyElement {
    let picking = sync.clone();
    h_flex()
        .id("quick-reactions")
        .role(Role::Group)
        .aria_label(tr::quick_reactions())
        .test_support()
        .flex_none()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .px_4()
        .pt_1()
        .pb_2()
        .children(quick_buttons(
            message,
            community,
            sync,
            QuickSize::Finger,
            cx,
        ))
        .child(
            round_button("quick-add-reaction", FINGER, cx)
                .icon(Icon::Smiley.sized(ACTION_ICON))
                .accessibility_label(tr::add_reaction())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    pick_reaction(message, community, &picking, window, cx)
                }),
        )
        .into_any_element()
}

/// A round button `across` wide, for the quick reactions of a menu or a sheet.
fn round_button(id: impl Into<ElementId>, across: Pixels, cx: &App) -> Button {
    Button::new(id)
        .ghost()
        .flex_none()
        .size(across)
        .p_0()
        .rounded(px(999.))
        .border_1()
        .border_color(transparent_black())
        .bg(cx.tokens().surface_hover)
}

/// Opens the emoji picker for `message` in a dialog, its search taking the keyboard, or on a
/// touch screen in a sheet, and reacts with what is picked, closing on the pick
/// (`ReactionPickerOverlay`). Picking an emoji
/// the reader already reacted with changes nothing, as on the deployment; a refusal (the cap on a
/// message's emoji) is said as a toast once the dialog has closed.
pub fn pick_reaction(
    message: MessageId,
    community: Option<CommunityId>,
    sync: &Sync,
    window: &mut Window,
    cx: &mut App,
) {
    let reacting = sync.clone();
    let react = move |picked: PickedEmoji, window: &mut Window, cx: &mut App| {
        toggle_reaction(&reacting, message, picked.reference(), false, window, cx);
    };
    if crate::layout::touch_only() {
        let label = tr::add_reaction().into();
        return emoji_picker::open_sheet(
            label,
            sync.clone(),
            community,
            Rc::new(react),
            None,
            window,
            cx,
        );
    }
    let picker = cx.new(|cx| {
        EmojiPicker::new(
            sync.clone(),
            community,
            Placement::Popover,
            Rc::new(move |picked: PickedEmoji, window, cx| {
                window.close_dialog(cx);
                react(picked, window, cx);
            }),
            Rc::new(|window, cx| window.close_dialog(cx)),
            window,
            cx,
        )
    });
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .title(tr::add_reaction())
            .w(POPOVER_WIDTH + px(32.))
            .child(
                div()
                    .id("reaction-picker")
                    .w(POPOVER_WIDTH)
                    .h(POPOVER_HEIGHT)
                    .child(picker.clone()),
            )
    });
}

/// Shows everyone who reacted to `message`: each emoji with its count, most popular first, and
/// those who reacted with the one chosen, `emoji` or else the most popular, earliest first, read a
/// page at a time.
pub fn open_reactions(
    message: MessageId,
    community: Option<CommunityId>,
    emoji: Option<String>,
    sync: &Sync,
    window: &mut Window,
    cx: &mut App,
) {
    let dialog = cx.new(|_| ReactionsDialog {
        sync: sync.clone(),
        message,
        community,
        chosen: emoji,
        lists: HashMap::new(),
        tabs_scroll: ScrollHandle::new(),
    });
    dialogs::open(window, cx, Enter::Nothing, move |modal, _, _| {
        modal
            .title(tr::reactions_heading())
            .w(px(480.))
            .large()
            .child(dialog.clone())
    });
}

/// Who reacted with one emoji, as read so far.
#[derive(Default)]
struct Reactors {
    users: Vec<UserId>,
    /// The cursor of the next page; `None` once the last is read.
    next: Option<String>,
    read: bool,
    loading: Option<Task<()>>,
    error: Option<String>,
}

struct ReactionsDialog {
    sync: Sync,
    message: MessageId,
    community: Option<CommunityId>,
    chosen: Option<String>,
    lists: HashMap<String, Reactors>,
    tabs_scroll: ScrollHandle,
}

impl ReactionsDialog {
    /// The message's reactions, most popular first; a stable sort keeps equally popular ones in
    /// the order first used.
    fn entries(&self) -> Vec<(String, i32)> {
        let store = self.sync.store();
        let mut entries: Vec<(String, i32)> = store
            .reactions(self.message)
            .map(|reactions| {
                reactions
                    .iter()
                    .map(|(emoji, reactions)| (emoji.clone(), reactions.count))
                    .collect()
            })
            .unwrap_or_default();
        entries.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        entries
    }

    /// The emoji whose people show: the one chosen while the message has it, else the most
    /// popular.
    fn shown_emoji(&self) -> Option<String> {
        let entries = self.entries();
        self.chosen
            .clone()
            .filter(|chosen| entries.iter().any(|(emoji, _)| emoji == chosen))
            .or_else(|| entries.first().map(|(emoji, _)| emoji.clone()))
    }

    fn choose(&mut self, emoji: String, cx: &mut Context<Self>) {
        let unread = self.lists.get(&emoji).is_none_or(|list| !list.read);
        self.chosen = Some(emoji.clone());
        if unread {
            self.read_more(&emoji, cx);
        }
        cx.notify();
    }

    /// Reads the next page of who reacted with `emoji`.
    fn read_more(&mut self, emoji: &str, cx: &mut Context<Self>) {
        let list = self.lists.entry(emoji.to_owned()).or_default();
        if list.loading.is_some() || (list.read && list.next.is_none()) {
            return;
        }
        list.error = None;
        let (sync, message, cursor) = (self.sync.clone(), self.message, list.next.clone());
        let key = emoji.to_owned();
        list.loading = Some(cx.spawn(async move |dialog, cx| {
            let page = sync.load_reactors(message, key.clone(), cursor).await;
            let _ = dialog.update(cx, |dialog, cx| {
                let base_url = dialog.sync.client().base_url().to_owned();
                let list = dialog.lists.entry(key).or_default();
                list.loading = None;
                match page {
                    Ok(page) => {
                        list.read = true;
                        for user in page.data {
                            if !list.users.contains(&user.id) {
                                list.users.push(user.id);
                            }
                        }
                        list.next = page.next_cursor;
                    }
                    Err(error) => list.error = Some(failure_text(&error, &base_url)),
                }
                cx.notify();
            });
        }));
    }

    /// Takes `user`'s reaction off, as a holder of Manage messages may.
    fn remove(&mut self, emoji: String, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, message) = (self.sync.clone(), self.message);
        cx.spawn_in(window, async move |dialog, cx| {
            let removed = sync
                .remove_users_reaction(message, emoji.clone(), user)
                .await;
            let _ = dialog.update_in(cx, |dialog, window, cx| {
                match removed {
                    Ok(()) => {
                        if let Some(list) = dialog.lists.get_mut(&emoji) {
                            list.users.retain(|held| *held != user);
                        }
                    }
                    Err(error) => say_failure(&dialog.sync, &error, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ReactionsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        // The emoji stand beside the people where there is room, and in a row above them where
        // one pane shows.
        let beside = medium_window(window);
        let entries = self.entries();
        if entries.is_empty() {
            return div()
                .text_sm()
                .text_color(tokens.ink_muted)
                .child(tr::no_reactions())
                .into_any_element();
        }
        let shown = self.shown_emoji().unwrap_or_default();
        // What is shown stays chosen as the counts change beneath it, until its last reaction
        // goes; then the most popular is shown, read the first time it is drawn.
        self.chosen = Some(shown.clone());
        let unread = self
            .lists
            .get(&shown)
            .is_none_or(|list| !list.read && list.loading.is_none() && list.error.is_none());
        if unread {
            self.read_more(&shown, cx);
        }
        let sync = self.sync.clone();
        let store = sync.store();
        let moderate = store.message(self.message).is_some_and(|message| {
            store
                .channel_access(message.channel_id)
                .contains(Permissions::MANAGE_MESSAGES)
        });
        let me = store.my_user_id();
        let tabs: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(at, (emoji, count))| {
                let (drawn, spoken) = emoji_key(emoji, self.community, &store, &sync, cx);
                let chosen = *emoji == shown;
                let emoji = emoji.clone();
                Button::new(("reaction-tab", at))
                    .ghost()
                    .selected(chosen)
                    .flex_none()
                    .when(beside, |tab| tab.w_full())
                    .accessibility_label(tr::reaction_count(&spoken, *count))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .gap_2()
                            .child(drawn)
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |dialog, _, _, cx| dialog.choose(emoji.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        const TABS: &str = "reaction-tabs";
        let tabs = match beside {
            true => div()
                .id(TABS)
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .w(px(112.))
                .max_h(px(384.))
                .overflow_y_scroll()
                .children(tabs),
            false => {
                let kept = entries.iter().position(|(emoji, _)| *emoji == shown);
                let scroll = &self.tabs_scroll;
                controls(TABS, scroll, kept.unwrap_or(0), tabs, window, cx).flex_none()
            }
        };
        let list = self.lists.get(&shown);
        let users = list.map(|list| list.users.clone()).unwrap_or_default();
        let loading = list.is_none_or(|list| list.loading.is_some());
        let more = list.is_some_and(|list| list.read && list.next.is_some());
        let error = list.and_then(|list| list.error.clone());
        let rows: Vec<AnyElement> = users
            .iter()
            .enumerate()
            .map(|(at, user)| {
                let name = self
                    .community
                    .and_then(|community| store.nickname(community, *user))
                    .map(str::to_owned)
                    .or_else(|| store.user(*user).map(|held| shown_name(held).to_owned()))
                    .unwrap_or_else(tr::unknown_user);
                let removable = moderate && Some(*user) != me;
                let (emoji, user) = (shown.clone(), *user);
                let icon = store.user(user).and_then(|held| held.icon);
                if on_the_way(user, &store) {
                    return waiting::rows(
                        ("reactor-loading", at),
                        tr::loading(),
                        1,
                        waiting::SMALL_PICTURE,
                    )
                    .into_any_element();
                }
                let color = name_color(&self.sync, user, self.community, cx);
                h_flex()
                    .id(("reactor-row", at))
                    .role(Role::ListItem)
                    .items_center()
                    .gap_2()
                    .px_1()
                    .py_1()
                    .text_sm()
                    .child(avatar(&name, icon, AvatarSize::Sm, &self.sync, cx))
                    .child(
                        crate::profile_card::name_button(
                            ("reactor", at),
                            &self.sync,
                            user,
                            name.clone(),
                            crate::profile_card::Place {
                                community: self.community,
                                channel: None,
                            },
                        )
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when_some(color, |name, color| name.text_color(color)),
                    )
                    .when(removable, |row| {
                        let label = tr::remove_reactor(&name);
                        row.child(
                            Button::new(("remove-reactor", at))
                                .ghost()
                                .around(Icon::X, 14., 4.)
                                .when(touch_only(), |button| button.size(FINGER_BUTTON))
                                .accessibility_label(label.clone())
                                .tooltip(label)
                                .on_click(cx.listener(move |dialog, _, window, cx| {
                                    dialog.remove(emoji.clone(), user, window, cx)
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let read_emoji = shown.clone();
        drop(store);
        div()
            .flex()
            .gap_3()
            .map(|panes| match beside {
                true => panes.flex_row_dir(cx).items_start(),
                false => panes.flex_col(),
            })
            .child(tabs.role(Role::Group).aria_label(tr::reactions_label()))
            .child(
                v_flex()
                    .id("reactors")
                    .map(|list| match beside {
                        true => list.flex_1(),
                        false => list.w_full(),
                    })
                    .min_w_0()
                    .max_h(px(384.))
                    .overflow_y_scroll()
                    .gap_1()
                    .child(
                        v_flex()
                            .id("reactor-list")
                            .role(Role::List)
                            .aria_label(tr::reacted_with_label(&shown))
                            .children(rows),
                    )
                    .when(loading, |list| {
                        list.child(
                            waiting::loading("reactors-loading")
                                .gap_1()
                                .children((0..2).map(|_| waiting::skeleton().h(px(24.)).w_full())),
                        )
                    })
                    .children(error.map(|error| {
                        div()
                            .id("reactors-failed")
                            .role(Role::Alert)
                            .text_sm()
                            .text_color(tokens.danger)
                            .child(error)
                    }))
                    .when(more && !loading, |list| {
                        list.child(
                            Button::new("reactors-more")
                                .outline()
                                .label(tr::show_more())
                                .on_click(cx.listener(move |dialog, _, _, cx| {
                                    dialog.read_more(&read_emoji, cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}
