//! A message's text drawn from `aspen_client_markup`'s tree, as the TypeScript client's
//! `Markdown.tsx` and the `.message-body` styles draw it: each line of text one `StyledText`
//! whose runs carry their own face, colour, and marks, with its links and spoilers as ranges
//! that answer a click. A link to a route of the home is drawn as a chip naming what it leads to
//! rather than its address (`SelfLink`), the address its tooltip.

use crate::auto_table::{self, AutoTable, CellText, ColumnCell, Columns};
use crate::code_colours::code_text;
use crate::contained::contained;
use crate::custom_emoji::{self, EmojiText, Glyph, MakeKey, Part};
use crate::fonts::{self, CodeFont};
use crate::icons::Icon;
use crate::manage::colors::{name_color, role_color};
use crate::message_text::{self, MessageText};
use crate::named_menu::NamedContextMenu as _;
use crate::person_menu;
use crate::profile_card::Place;
use crate::selectable::SelectableLine;
use crate::sideways::Sideways;
use crate::text_boxes::{self, BoxedText, TextBox};
use crate::theme::ActiveTokens as _;
use crate::tip::Tip as _;
use aspen_client_core::i18n::{self, holds_right_to_left, reads_right_to_left, tr};
use aspen_client_core::identity::shown_name;
use aspen_client_core::route::{link_dm, link_names};
use aspen_client_core::safe_url::message_link_url;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_client_markup::draw::{Block, Footnote, List, Piece, RichText, Run, Style, Table};
use aspen_client_markup::links::SelfLinkTarget;
use aspen_client_markup::syntax::{Align, MentionKind};
use aspen_client_markup::{Document, KnownHosts, LinkTarget, link_target};
use aspen_wire::mention::Mentions;
use aspen_wire::{ChannelId, CommunityId, CustomEmojiId, MessageId, RoleId, UserId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

mod words;

pub(crate) use words::words;

/// A spoiler of one message, by the place of its line among the message's lines of text and its
/// place among that line's spoilers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpoilerKey {
    pub message: MessageId,
    pub text: usize,
    pub spoiler: usize,
}

/// What a click on a message's text asks of the conversation.
#[derive(Debug, Clone)]
pub enum Clicked {
    Reveal(SpoilerKey),
    /// A link, as `href` writes it, to `target`.
    Open {
        target: LinkTarget,
        href: String,
    },
}

/// A link in a message's text that a right click landed on, which the message's menu offers to
/// open and to copy the address of (`underPointer` in `MessageContextMenu.tsx`).
#[derive(Debug, Clone)]
pub struct PointedLink {
    pub target: LinkTarget,
    pub href: String,
}

/// Where a message's text records the link a right click lands on, for the message's menu, which
/// opens next, to take.
pub type Pointed = Rc<RefCell<Option<PointedLink>>>;

/// Answers a click on a message's text.
pub type OnClick = Rc<dyn Fn(Clicked, &mut Window, &mut App)>;

/// A link drawn as the names of what it leads to.
struct Chip {
    /// The names, from the outside in, with a caret between each two.
    shown: String,
    /// The names as a screen reader hears them, a comma between each two.
    spoken: String,
    /// Where in `shown` a name on its way stands, drawn as a skeleton ([`NAME_SKELETON`]).
    skeleton: Option<Range<usize>>,
}

/// A word-sized stand-in for a name on its way (`NameSkeleton`, `w-16`): figure spaces, which
/// do not break, drawn as a solid block.
const NAME_SKELETON: &str = "\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}";

/// The room a table's cell adds to its text across (`.message-body td`'s `padding: 0.25rem
/// 0.5rem` and `border: 1px`); its cells are drawn with these.
const TABLE_FRAME: auto_table::Frame = auto_table::Frame {
    padding: rems(0.5),
    rule: px(1.),
};

/// What separates two names in a chip (`CaretRight`); mirrored where the line reads right to
/// left, as a bidirectionally mirrored character.
const CARET: &str = " \u{203A} ";

/// What holds a name apart from the words around it in a line with right-to-left text
/// ([`Written::name`]): Unicode's isolates, each three bytes, the first closed by [`APART_END`].
/// A name reads in its line's direction, as one in a box of its own does, which Chromium's
/// `<button>` for the TypeScript client's tags is.
const APART: &str = "\u{2066}";
const APART_RIGHT_TO_LEFT: &str = "\u{2067}";
/// What holds apart words that are the app's own, which read in their own language's direction: a
/// mark after the text, which would otherwise be ordered with the text's last words, or, written
/// in the script of a link, with everything since.
const APART_AS_WRITTEN: &str = "\u{2068}";
const APART_END: &str = "\u{2069}";

/// What drawing a message's text needs beyond the text.
pub struct Drawing<'a> {
    pub message: MessageId,
    pub store: &'a RecordStore,
    /// The community whose roles and nicknames tags are named by; `None` in a DM.
    pub community: Option<CommunityId>,
    pub hosts: &'a KnownHosts,
    pub revealed: &'a HashSet<SpoilerKey>,
    pub on_click: OnClick,
    /// Asked for the pictures of custom emoji the store lacks, and the DMs links name; `None`
    /// for text outside any deployment's session (a deployment's documents), which holds neither.
    pub sync: Option<&'a Sync>,
    /// Whether the deployment's files may be read over plain HTTP (`media_url`).
    pub loopback: bool,
    /// The size and spacing the message is drawn at, which part its paragraphs.
    pub text: MessageText,
    /// The tags the deployment counted in the message (`Message.mentions`): each is a chip, a
    /// person's opening their card, and a tag it did not count (its author could not make it)
    /// is plain text naming whom it would have tagged. [`NO_MENTIONS`] for text that is not a
    /// posted message's.
    pub mentions: &'a Mentions,
    /// The channel the message was sent in, which a tagged person's card is opened in.
    pub channel: Option<ChannelId>,
    /// Where a right click on a link records it, for a message whose menu offers links; `None`
    /// where its menu does not.
    pub pointed: Option<Pointed>,
    /// Whether a pointer selects the text: not a message's on a touch screen, where a finger held
    /// on it opens the message's actions, Copy text among them (`select-none`).
    pub selectable: bool,
    /// Whether addresses are links: not in the system account's notices, which quote names
    /// others chose (`MessageBody`'s `fromSystem`), so nothing in them seems vouched for.
    pub links: bool,
}

impl Drawing<'_> {
    /// `line`, which draws `text` as `layout` lays it out, as part of the window's selection where
    /// the text can be selected, but for `hidden`, what of it a concealed spoiler hides. What
    /// lies in `copied_as` is copied as the text beside it.
    fn selectable(
        &self,
        id: ElementId,
        text: &SharedString,
        layout: &TextLayout,
        copied_as: Vec<(Range<usize>, SharedString)>,
        hidden: Vec<Range<usize>>,
        line: AnyElement,
    ) -> AnyElement {
        if self.selectable {
            SelectableLine::new(id, text.clone(), layout.clone(), line)
                .leaving_out(hidden)
                .copying_as(copied_as)
                .into_any_element()
        } else {
            line
        }
    }
}

/// No tag counted: every tag in the text drawn plain.
pub static NO_MENTIONS: Mentions = Mentions {
    users: Vec::new(),
    roles: Vec::new(),
    everyone: false,
};

/// A mark drawn where a message's text ends (`MessageBody`'s `afterText`).
pub enum AfterMark {
    /// Words drawn faint, with what their tooltip says: the edited mark, or the plugins that
    /// changed the text.
    Words { text: String, tip: String },
    /// The bookmark of a message the reader saved (`SavedMark`), named for assistive technology
    /// and on hover, where the message ends with its text.
    Saved,
    /// When a message continuing its author's group was sent ([`GroupTime`]).
    Time(GroupTime),
}

/// When a message continuing its author's group was sent (`MessageItem`'s `trailing`): `shown`,
/// the time of day, faint, with `full`, its date and time, on hover. It is `visible` while the
/// pointer is over the message or focus is in it; otherwise its room is kept, unseen, so
/// showing it moves nothing. Its row says both to assistive technology, so it is not read out
/// here, seen or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTime {
    pub shown: String,
    pub full: String,
    pub visible: bool,
}

/// Whether a message by `author` is drawn with its links ([`Drawing::links`]): unless the
/// system account wrote it.
pub fn vouched(store: &RecordStore, author: UserId) -> bool {
    !store.user(author).is_some_and(|user| user.system)
}

/// Draws `document`, the text of `drawing.message`, read from `source`, which is shown as it was
/// written if drawing the document fails ([`contained`]).
pub fn body(document: &Document, source: &str, drawing: &Drawing, cx: &App) -> AnyElement {
    body_after(document, source, drawing, &[], cx)
}

/// Draws `document` as [`body`] does, with `after` where its text ends: after its last word
/// where the line has room, beside a last block whose lines are not text.
pub fn body_after(
    document: &Document,
    source: &str,
    drawing: &Drawing,
    after: &[AfterMark],
    cx: &App,
) -> AnyElement {
    contained(
        "a message's text",
        || {
            let mut drawer = Drawer {
                drawing,
                cx,
                texts: 0,
                lists: 0,
                tables: 0,
                codes: 0,
                room: None,
                weight: FontWeight::NORMAL,
                heading: None,
                ink: cx.theme().foreground,
                aligned: false,
                after,
            };
            drawer
                .blocks(&document.blocks, false)
                .id("message-body")
                .test_support()
                .into_any_element()
        },
        || plain(source, drawing.message, after, cx),
    )
}

/// `source`, the text of `message`, as it was written, with `after` under it: a text whose
/// drawing failed.
fn plain(source: &str, message: MessageId, after: &[AfterMark], cx: &App) -> AnyElement {
    v_flex()
        .w_full()
        .child(SharedString::from(source.to_owned()))
        .when(!after.is_empty(), |text| {
            text.child(after_line(
                SharedString::from(format!("after-plain-{message}")),
                message,
                after,
                cx,
            ))
        })
        .into_any_element()
}

/// `after`, the marks of `message`, as a line of its own, for a message whose text is not drawn
/// or ends with a block whose lines are not text.
pub fn after_line(
    id: impl Into<ElementId>,
    message: MessageId,
    after: &[AfterMark],
    cx: &App,
) -> Stateful<Div> {
    let faint = cx.tokens().ink_faint;
    div()
        .id(id)
        .flex()
        .flex_wrap()
        .gap_x_1()
        .text_xs()
        .text_color(faint)
        .children(after.iter().enumerate().map(|(at, mark)| {
            match mark {
                AfterMark::Words { text, tip } => div()
                    .id(("after-mark", at))
                    .aria_label(text.clone())
                    .child(text.clone())
                    .described_tip(tip.clone())
                    .into_any_element(),
                AfterMark::Saved => crate::message_actions::saved_mark(
                    ElementId::Name(format!("saved-{}", message.0).into()),
                    cx,
                ),
                AfterMark::Time(time) => time_mark(("after-time", at), time, cx),
            }
        }))
}

/// A grouped message's time ([`AfterMark::Time`]) drawn on its own, after a block. Unseen, it
/// keeps its room but draws nothing and offers no tooltip.
pub fn time_mark(id: impl Into<ElementId>, time: &GroupTime, cx: &App) -> AnyElement {
    div()
        .id(id)
        .test_support()
        .text_xs()
        .text_color(cx.tokens().ink_faint)
        .whitespace_nowrap()
        .when(!time.visible, |time| time.invisible())
        .child(time.shown.clone())
        .described_tip(time.full.clone())
        .into_any_element()
}

/// The chip a link to `target` is drawn as, asking for the DM it names when the store lacks it,
/// whose title names it.
fn chip(
    target: &SelfLinkTarget,
    store: &RecordStore,
    hosts: &KnownHosts,
    sync: Option<&Sync>,
) -> Chip {
    if let (Some(dm), Some(sync)) = (link_dm(target), sync) {
        sync.ensure_channel(dm);
    }
    let home = hosts.home.first().map_or("", String::as_str);
    let names = link_names(target, store, home);
    // A DM leads the names of a link into it; while it is read, a skeleton stands in.
    let reading = link_dm(target).is_some_and(|dm| {
        store.channel(dm).is_none() && sync.is_some_and(|sync| sync.channel_loading(dm))
    });
    match names.split_first() {
        Some((_, rest)) if reading => {
            let shown = std::iter::once(NAME_SKELETON.to_owned())
                .chain(rest.iter().cloned())
                .collect::<Vec<_>>();
            let spoken = std::iter::once(tr::loading())
                .chain(rest.iter().cloned())
                .collect::<Vec<_>>();
            Chip {
                shown: shown.join(CARET),
                spoken: spoken.join(", "),
                skeleton: Some(0..NAME_SKELETON.len()),
            }
        }
        _ => Chip {
            shown: names.join(CARET),
            spoken: names.join(", "),
            skeleton: None,
        },
    }
}

/// What a tag shows: the name of whom it tags, or what was written where it names no one the
/// reader can see (`Mention`).
fn tag_shown(
    kind: MentionKind,
    id: &str,
    text: &str,
    store: &RecordStore,
    community: Option<CommunityId>,
    sync: Option<&Sync>,
) -> String {
    let named = match kind {
        MentionKind::Everyone => Some("everyone".to_owned()),
        // Someone the store lacks is asked for, and named once they arrive, as the TypeScript
        // client's `PersonName` does.
        MentionKind::User => uuid::Uuid::parse_str(id)
            .ok()
            .map(UserId::from)
            .and_then(|user| {
                called(user, community, store)
                    .or_else(|| Some(crate::person_chip::name_in(user, community, sync?)))
            }),
        MentionKind::Role => uuid::Uuid::parse_str(id)
            .ok()
            .map(RoleId::from)
            .and_then(|role| store.role(role))
            .map(|role| role.name.clone()),
    };
    named.map_or_else(
        || text.to_owned(),
        |name| format!("@{}", i18n::inside(name)),
    )
}

/// What `user` is called in `community`: their nickname there, else the name they show; `None`
/// while the store lacks them.
fn called(user: UserId, community: Option<CommunityId>, store: &RecordStore) -> Option<String> {
    community
        .and_then(|community| store.nickname(community, user))
        .map(str::to_owned)
        .or_else(|| store.user(user).map(|user| shown_name(user).to_owned()))
}

struct Drawer<'a, 'b> {
    drawing: &'a Drawing<'b>,
    cx: &'a App,
    /// How many lines of text are drawn so far, which names the next one's spoilers.
    texts: usize,
    /// How many lists, tables, and code blocks are drawn so far, which names the next of each.
    lists: usize,
    tables: usize,
    codes: usize,
    /// How many spaces a custom emoji's room is, worked out at its first.
    room: Option<usize>,
    /// The weight the line drawn is set in, as the TypeScript client's stylesheets set it on what
    /// holds the line: 600 in a heading (`.message-body h1`…), 700 in a table's head (a
    /// browser's `th`), normal elsewhere. Each run names its own face, which a weight set on what
    /// holds the line does not reach.
    weight: FontWeight,
    /// The level of the heading the line drawn is, where it is one.
    heading: Option<usize>,
    /// What the text is drawn in where nothing in it says: muted in a quote and in the footnotes,
    /// as what holds them is.
    ink: Hsla,
    /// Whether the line drawn is aligned by what holds it (a table's cell), rather than set right
    /// where it reads right to left as a paragraph is.
    aligned: bool,
    /// What is drawn where the text ends.
    after: &'a [AfterMark],
}

/// A line's text as it is set, and the runs it is drawn in.
struct Measure {
    text: SharedString,
    runs: Vec<TextRun>,
}

/// A line's text as it is set and as it is read out, with its custom emoji.
#[derive(Default)]
struct Written {
    text: String,
    /// The text with each emoji's `:name:` where its room is.
    spoken: String,
    /// Each emoji's room in `text`, with what it shows.
    glyphs: Vec<(Range<usize>, Glyph)>,
    /// Where each mark after the text lies in `text`, with its tooltip.
    after: Vec<(Range<usize>, String)>,
    /// The room of a [`GroupTime`] that is not visible, drawn in no colour.
    unseen: Option<Range<usize>>,
    /// The room [`AfterMark::Saved`]'s bookmark is drawn over.
    saved: Option<Range<usize>>,
    /// Whether `text` holds what is not read out ([`AfterMark::Time`]), so the line is read as
    /// `spoken`.
    unspoken: bool,
    /// Whether the line holds right-to-left text, and so each name in it is held apart
    /// ([`APART`]).
    mixed: bool,
    /// Where each [`APART`] lies in `text`, and each [`APART_END`]: drawn as nothing, and neither
    /// read out nor copied.
    apart: Vec<Range<usize>>,
}

impl Written {
    /// Writes `shown`, a name that stands where its author wrote an id, read out as `spoken`. Where
    /// the line holds right-to-left text it is held apart from the words around it, so two names
    /// side by side stay in the order they were written whatever scripts they are in: without it
    /// the two, and a link beside them, are ordered as one piece of the script they share.
    fn name(&mut self, shown: &str, spoken: &str) {
        self.held(APART, shown);
        self.spoken.push_str(spoken);
    }

    /// Writes `shown`, held apart by `mark` where the line holds right-to-left text, and returns
    /// where it lies.
    fn held(&mut self, mark: &str, shown: &str) -> Range<usize> {
        if self.mixed {
            self.hold(mark);
        }
        let start = self.text.len();
        self.text.push_str(shown);
        let room = start..self.text.len();
        if self.mixed {
            self.hold(APART_END);
        }
        room
    }

    fn hold(&mut self, mark: &str) {
        let start = self.text.len();
        self.text.push_str(mark);
        self.apart.push(start..self.text.len());
        self.unspoken = true;
    }

    /// What is copied as other than it is drawn, in order, with what it is copied as: a custom
    /// emoji as its `:name:`, the `alt` of the TypeScript client's picture, and as nothing one
    /// nobody knows, the Saved marker, and what draws nothing (what holds a name apart, and where
    /// a line may break beside a picture).
    fn copied_as(&self) -> Vec<(Range<usize>, SharedString)> {
        let pictures = self.glyphs.iter().map(|(room, _)| room).chain(&self.saved);
        let mut copied: Vec<_> = pictures
            .flat_map(custom_emoji::beside_room)
            .chain(self.apart.iter().chain(&self.saved).cloned())
            .map(|room| (room, SharedString::default()))
            .chain(self.glyphs.iter().map(|(room, glyph)| {
                let name = match glyph {
                    Glyph::Unknown => String::new(),
                    Glyph::Blank { .. } | Glyph::Picture { .. } => glyph.spoken(),
                };
                (room.clone(), name.into())
            }))
            .collect();
        copied.sort_by_key(|(room, _)| room.start);
        copied
    }

    /// Whether the line reads right to left, which its names are then set to follow. The names
    /// held apart decide nothing of it: the author's own words do.
    fn settle_direction(&mut self) -> bool {
        let right_to_left = reads_right_to_left(&self.text);
        if right_to_left {
            for mark in &self.apart {
                if self.text[mark.clone()] == *APART {
                    self.text.replace_range(mark.clone(), APART_RIGHT_TO_LEFT);
                }
            }
        }
        right_to_left
    }
}

impl Drawer<'_, '_> {
    fn paragraph_gap(&self) -> Rems {
        self.drawing.text.paragraph_gap(message_text::BODY)
    }

    /// Blocks one under another, apart by what a line's height adds to its text, or close
    /// together in a tight list's item.
    fn blocks(&mut self, blocks: &[Block], tight: bool) -> Div {
        let gap = if tight {
            rems(0.)
        } else {
            self.paragraph_gap()
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap(gap)
            .children(blocks.iter().map(|block| self.block(block)))
    }

    fn block(&mut self, block: &Block) -> AnyElement {
        let theme = self.cx.theme();
        match block {
            Block::Paragraph(text) => self.text(text).into_any_element(),
            Block::Heading { level, text } => {
                let size = match level {
                    1 => rems(1.25),
                    2 => rems(1.125),
                    _ => message_text::BODY,
                };
                self.weight = FontWeight::SEMIBOLD;
                self.heading = Some(usize::from(*level));
                let line = self.text(text);
                self.heading = None;
                self.weight = FontWeight::NORMAL;
                div().text_size(size).child(line).into_any_element()
            }
            Block::Quote(blocks) => {
                let (line, muted) = (theme.border, theme.muted_foreground);
                let id = self.list_id("quote");
                let ink = std::mem::replace(&mut self.ink, muted);
                let quoted = self.blocks(blocks, false);
                self.ink = ink;
                div()
                    .id(id)
                    .role(Role::Blockquote)
                    .border_s(px(3.), self.cx)
                    .border_color(line)
                    .ps(rems(0.75), self.cx)
                    .text_color(muted)
                    .child(quoted)
                    .into_any_element()
            }
            Block::List(list) => self.list(list),
            Block::Code { language, text } => div()
                .w_full()
                .child(self.code(language.as_deref(), text))
                .into_any_element(),
            // At the line's start, as wide as its columns ([`AutoTable`]).
            Block::Table(table) => div()
                .w_full()
                .flex()
                .flex_row_dir(self.cx)
                .child(self.table(table))
                .into_any_element(),
            Block::Rule => {
                let line = theme.border;
                div()
                    .id(self.list_id("rule"))
                    .role(Role::Splitter)
                    .h(px(1.))
                    .w_full()
                    .bg(line)
                    .into_any_element()
            }
            Block::AfterText => after_line("after-text", self.drawing.message, self.after, self.cx)
                .into_any_element(),
            // As the TypeScript client's `.message-after-row` lays it out, marks or none: code
            // and a table as wide as what they hold, the marks beside the block where they fit
            // and under it where they do not (the row wraps), a block wider than the line
            // narrowed to it (code scrolling sideways, a table's text wrapping), and a rule
            // growing to fill what the marks leave.
            Block::AfterRow(block) => {
                let block_of_row = match &**block {
                    Block::Code { language, text } => {
                        div().min_w_0().child(self.code(language.as_deref(), text))
                    }
                    Block::Table(table) => div().min_w_0().child(self.table(table)),
                    Block::Rule => div()
                        .flex_grow(1.)
                        .min_w(rems(3.))
                        .self_center()
                        .child(self.block(block)),
                    Block::Paragraph(_)
                    | Block::Heading { .. }
                    | Block::Quote(_)
                    | Block::List(_)
                    | Block::AfterText
                    | Block::AfterRow(_)
                    | Block::Footnotes(_) => div().w_full().min_w_0().child(self.block(block)),
                }
                .id("after-row-block")
                .test_support();
                div()
                    .w_full()
                    .flex()
                    .flex_row_dir(self.cx)
                    .flex_wrap()
                    .items_end()
                    .gap_x_1()
                    .gap_y(rems(0.25))
                    .child(block_of_row)
                    .when(!self.after.is_empty(), |row| {
                        row.child(after_line(
                            "after-row",
                            self.drawing.message,
                            self.after,
                            self.cx,
                        ))
                    })
                    .into_any_element()
            }
            Block::Footnotes(notes) => self.footnotes(notes),
        }
    }

    /// A code block, as wide as its longest line unless its parent makes it wider, which a
    /// block's own place does ([`Self::block`]) and a row of marks beside it does not. Its lines
    /// never wrap: one longer than the block scrolls it sideways (`pre`'s `overflow-x: auto`),
    /// and while one does the block is a tab stop the arrow keys scroll, as a browser makes a
    /// scroller with nothing focusable in it one ([`Sideways::reached_while_scrolling`]).
    /// Unnamed, as the `pre` is; its code is read as text. Its lines are part of the window's
    /// selection as a paragraph's are ([`SelectableLine`]), those scrolled out of sight too: a
    /// selection's ends are kept where they lie in the code, not in the window.
    fn code(&mut self, language: Option<&str>, text: &str) -> Sideways {
        let index = self.codes;
        self.codes += 1;
        let theme = self.cx.theme();
        let code = SharedString::from(text.trim_end_matches('\n').to_owned());
        let styled = code_text(code.clone(), language, self.cx);
        let layout = styled.layout().clone();
        let selectable = self.drawing.selectable(
            ElementId::NamedInteger("selectable-code".into(), index as u64),
            &code,
            &layout,
            Vec::new(),
            Vec::new(),
            styled.into_any_element(),
        );
        Sideways::new(("code", index))
            .reached_while_scrolling()
            .role(Role::ScrollView)
            .rounded_md()
            .px_3()
            .py_2()
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .code_font(self.cx)
            .text_size(message_text::CODE)
            .whitespace_nowrap()
            // The code as wide as its longest line, which is what the block scrolls over.
            .flex()
            .child(
                div()
                    .id("code-text")
                    .test_support()
                    .flex_none()
                    // Code reads left to right whichever way the app does, its lines starting
                    // at the left of the lines it scrolls over, as a paragraph is set by the
                    // way its own text reads.
                    .text_left()
                    .role(Role::Code)
                    .aria_label(code)
                    .child(selectable),
            )
    }

    /// Names the next of the blocks that hold others: lists, quotes, and the rules between.
    fn list_id(&mut self, kind: &'static str) -> ElementId {
        let index = self.lists;
        self.lists += 1;
        (kind, index).into()
    }

    fn list(&mut self, list: &List) -> AnyElement {
        v_flex()
            .id(self.list_id("list"))
            .role(Role::List)
            .min_w_0()
            .when(!list.tight, |items| items.gap(self.paragraph_gap()))
            .children(list.items.iter().enumerate().map(|(at, item)| {
                let marker: SharedString = match (item.checked, list.start) {
                    (Some(true), _) => "☑".into(),
                    (Some(false), _) => "☐".into(),
                    (None, Some(start)) => format!("{}.", start as usize + at).into(),
                    (None, None) => "•".into(),
                };
                // A number or a box is read before what it marks; a dot says only that this is an
                // item, which its role does.
                let says = item.checked.is_some() || list.start.is_some();
                h_flex()
                    .id(("item", at))
                    .role(Role::ListItem)
                    .flex_row_dir(self.cx)
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .id("marker")
                            .when(!says, |marker| {
                                marker.role(Role::ListMarker).aria_hidden(true)
                            })
                            .flex_none()
                            .min_w(rems(1.))
                            .text_end(self.cx)
                            .child(marker),
                    )
                    .child(self.blocks(&item.blocks, list.tight).flex_1())
            }))
            .into_any_element()
    }

    /// A table, each row holding only the cells written (`tableRow`), laid out as the TypeScript
    /// client's `<table>` is ([`AutoTable`]): each column as wide as what it holds, wrapping only
    /// where the line runs out. The head's cells are centred where their column names no side,
    /// as a browser centres a `th`, and every cell's text sits in the middle of its row's height,
    /// as a `td`'s does.
    fn table(&mut self, table: &Table) -> AnyElement {
        let index = self.tables;
        self.tables += 1;
        let (line, head) = {
            let theme = self.cx.theme();
            (theme.border, theme.muted)
        };
        let count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let columns = Columns::default();
        let mut measured = Vec::new();
        let mut rows = Vec::with_capacity(table.rows.len());
        for (row, cells) in table.rows.iter().enumerate() {
            let mut drawn = Vec::with_capacity(cells.len() + 1);
            for (column, text) in cells.iter().enumerate() {
                let align = table.align.get(column).copied().unwrap_or(Align::None);
                let headed = row == 0;
                self.weight = if headed {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                };
                self.aligned = headed || align != Align::None;
                let (written, measure) = self.text_measured(text);
                self.weight = FontWeight::NORMAL;
                self.aligned = false;
                measured.push(CellText {
                    column,
                    text: measure.text,
                    runs: measure.runs,
                });
                // Each cell written draws its own rule and ground, and a row short of cells ends
                // where they do, nothing drawn in their place (`tableRow`). Neighbouring cells
                // overlap by their rule, so two rules meet as one, as `border-collapse` draws
                // them.
                let cell = div()
                    .id(("table-cell", column))
                    .test_support()
                    .role(if headed {
                        Role::ColumnHeader
                    } else {
                        Role::Cell
                    })
                    .aria_column_index(column)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(TABLE_FRAME.padding)
                    .py_1()
                    .border_1()
                    .border_color(line)
                    .when(headed, |cell| cell.bg(head))
                    .when(column > 0, |cell| cell.ms(-TABLE_FRAME.rule, self.cx))
                    // A column with no alignment written takes the reading direction's, but for
                    // the head's cells, which are centred; one written left or right is that
                    // side, as GFM writes `text-align`.
                    .map(|cell| match align {
                        Align::None if headed => cell.text_center(),
                        Align::None => cell.text_start(self.cx),
                        Align::Left => cell.text_left(),
                        Align::Center => cell.text_center(),
                        Align::Right => cell.text_right(),
                    })
                    .child(written);
                drawn.push(ColumnCell::new(&columns, column, cell).into_any_element());
            }
            if cells.len() < count {
                drawn.push(ColumnCell::rest(&columns, cells.len()).into_any_element());
            }
            rows.push(
                div()
                    .id(("table-row", row))
                    .test_support()
                    .role(Role::Row)
                    .aria_row_index(row)
                    .flex()
                    .flex_row_dir(self.cx)
                    .when(row > 0, |row| row.mt(-TABLE_FRAME.rule))
                    .children(drawn),
            );
        }
        let body = div()
            .id(("table", index))
            .test_support()
            .role(Role::Table)
            .aria_row_count(table.rows.len())
            .aria_column_count(count)
            .flex()
            .flex_col()
            .children(rows);
        AutoTable::new(columns, count, measured, TABLE_FRAME, body).into_any_element()
    }

    fn footnotes(&mut self, notes: &[Footnote]) -> AnyElement {
        let (line, muted) = {
            let theme = self.cx.theme();
            (theme.border, theme.muted_foreground)
        };
        let ink = std::mem::replace(&mut self.ink, muted);
        let footnotes = v_flex()
            .id(self.list_id("footnotes"))
            .role(Role::List)
            .pt_2()
            .border_t_1()
            .border_color(line)
            .text_xs()
            .text_color(muted)
            .children(notes.iter().enumerate().map(|(at, note)| {
                h_flex()
                    .id(("item", at))
                    .role(Role::ListItem)
                    .flex_row_dir(self.cx)
                    .items_start()
                    .gap_1()
                    .child(div().flex_none().child(format!("{}.", at + 1)))
                    .child(self.blocks(&note.blocks, true).flex_1())
            }))
            .into_any_element();
        self.ink = ink;
        footnotes
    }

    /// A line of text: its runs set as one piece, set right where it reads right to left, with
    /// its links and spoilers answering a click.
    fn text(&mut self, text: &RichText) -> AnyElement {
        self.text_measured(text).0
    }

    /// [`Self::text`], with what it writes and the runs it draws it in, by which a table measures
    /// its cell ([`AutoTable`]).
    fn text_measured(&mut self, text: &RichText) -> (AnyElement, Measure) {
        let index = self.texts;
        self.texts += 1;
        let drawing = self.drawing;
        let concealed: Vec<bool> = (0..text.spoilers.len())
            .map(|spoiler| {
                !drawing.revealed.contains(&SpoilerKey {
                    message: drawing.message,
                    text: index,
                    spoiler,
                })
            })
            .collect();

        // Text nobody vouches for has no links: every address in it is drawn as its text.
        let links = if drawing.links { &text.links[..] } else { &[] };
        let targets: Vec<LinkTarget> = links
            .iter()
            .map(|link| link_target(&link.href, drawing.hosts))
            .collect();
        let chips: Vec<Option<Chip>> = targets
            .iter()
            .map(|target| match target {
                LinkTarget::SelfLink(target) => {
                    Some(chip(target, drawing.store, drawing.hosts, drawing.sync))
                }
                LinkTarget::Invite { .. } | LinkTarget::External(_) | LinkTarget::Text => None,
            })
            .collect();
        // The link whose chip `at`, a run of it, is drawn as.
        let chip_of = |at: usize| {
            let link = links.iter().position(|link| link.runs.contains(&at))?;
            Some((link, chips[link].as_ref()?))
        };

        let mixed = text.runs.iter().any(|run| match &run.piece {
            Piece::Text(text) | Piece::Code(text) => holds_right_to_left(text),
            Piece::Mention { kind, id, text } => {
                holds_right_to_left(&self.tag_shown(*kind, id, text))
            }
            Piece::AfterText => self.after.iter().any(|mark| match mark {
                AfterMark::Words { text, .. } => holds_right_to_left(text),
                AfterMark::Time(time) => holds_right_to_left(&time.shown),
                AfterMark::Saved => false,
            }),
            Piece::Break | Piece::CustomEmoji { .. } | Piece::FootnoteReference { .. } => false,
        }) || chips
            .iter()
            .flatten()
            .any(|chip| holds_right_to_left(&chip.shown));
        let mut line = Written {
            mixed,
            ..Written::default()
        };
        let mut runs = Vec::with_capacity(text.runs.len());
        // Where the concealed spoilers' runs lie in the text, by byte.
        let mut concealed_rooms: Vec<Range<usize>> = Vec::new();
        // What is drawn behind the line's code, tags, and chips.
        let mut boxes: Vec<TextBox> = Vec::new();
        // Where each run lies in `written`, by byte.
        let mut spans: Vec<Range<usize>> = Vec::with_capacity(text.runs.len());
        // Where what is read out of each run lies in `line.spoken`, by byte.
        let mut spoken_spans: Vec<Range<usize>> = Vec::with_capacity(text.runs.len());
        // Where each counted tag of someone lies in `written`, with whom it tags, for a right click
        // to find; only where the text is of a deployment whose people can be shown. A click opens
        // their card through the tag's key ([`Self::person_key`]).
        let mut people: Vec<(Range<usize>, UserId)> = Vec::new();
        for (at, run) in text.runs.iter().enumerate() {
            let start = line.text.len();
            let spoken = line.spoken.len();
            let chip = chip_of(at);
            let mut skeleton = None;
            match chip {
                // A chip is written once, in its first run's place; its other runs take none.
                Some((link, chip)) => {
                    if links[link].runs.start == at {
                        let held = if mixed { APART.len() } else { 0 };
                        skeleton = chip
                            .skeleton
                            .as_ref()
                            .map(|room| room.start + held..room.end + held);
                        line.name(&chip.shown, &chip.spoken);
                    }
                }
                None => self.write(run, &mut line),
            }
            let in_link = links.iter().any(|link| link.runs.contains(&at));
            let hidden = text
                .spoilers
                .iter()
                .zip(&concealed)
                .any(|(spoiler, concealed)| *concealed && spoiler.contains(&at));
            // What a concealed spoiler hides is not heard either: its key says it is there.
            if hidden {
                line.spoken.truncate(spoken);
            }
            spoken_spans.push(spoken..line.spoken.len());
            let written = &line.text;
            if let Piece::Mention {
                kind: MentionKind::User,
                id,
                ..
            } = &run.piece
                && drawing.sync.is_some()
                && let Some(user) = self.counted_user(id)
            {
                people.push((start..written.len(), user));
            }
            spans.push(start..written.len());
            if hidden {
                concealed_rooms.push(start..written.len());
            }
            if written.len() > start {
                let marks = Marks {
                    link: in_link,
                    chip: chip.is_some(),
                    hidden,
                };
                if !hidden {
                    boxes.extend(self.run_box(run, start..written.len(), chip.is_some()));
                }
                let style = self.run_style(run, written.len() - start, marks);
                let unseen = line
                    .unseen
                    .clone()
                    .filter(|_| matches!(run.piece, Piece::AfterText));
                match (skeleton.filter(|_| !hidden), unseen) {
                    (Some(skeleton), _) => runs.extend(skeleton_runs(style, skeleton, self.cx)),
                    (None, Some(room)) => {
                        runs.extend(unseen_runs(style, room.start - start..room.end - start))
                    }
                    (None, None) => runs.push(style),
                }
            }
        }
        let range_of = |runs: &Range<usize>| -> Range<usize> {
            let start = spans.get(runs.start).map_or(0, |span| span.start);
            let end = runs
                .end
                .checked_sub(1)
                .and_then(|last| spans.get(last))
                .map_or(start, |span| span.end);
            start..end
        };
        // A spoiler's box lies under those of what it holds.
        boxes.splice(
            0..0,
            text.spoilers
                .iter()
                .zip(&concealed)
                .map(|(spoiler, concealed)| {
                    TextBox::spoiler(range_of(spoiler), *concealed, self.cx.tokens())
                }),
        );
        // A concealed spoiler takes the click over a link inside it: revealing comes first.
        let mut clicks: Vec<(Range<usize>, Clicked)> = Vec::new();
        // What the keyboard reaches of the line, each by the runs it is drawn over.
        let mut keys: Vec<(Range<usize>, MakeKey)> = Vec::new();
        for (spoiler, range) in text.spoilers.iter().enumerate() {
            if concealed[spoiler] {
                let key = SpoilerKey {
                    message: drawing.message,
                    text: index,
                    spoiler,
                };
                clicks.push((range_of(range), Clicked::Reveal(key)));
                keys.push((range.clone(), self.spoiler_key(key)));
            }
        }
        // The links that open something, which a tag inside one leaves the press to.
        let opening: Vec<Range<usize>> = links
            .iter()
            .zip(&targets)
            .filter(|(_, target)| !matches!(target, LinkTarget::Text))
            .map(|(link, _)| link.runs.clone())
            .collect();
        // A tag counted of a person is a button over its text, opening their card.
        for (at, run) in text.runs.iter().enumerate() {
            let Piece::Mention {
                kind: MentionKind::User,
                id,
                ..
            } = &run.piece
            else {
                continue;
            };
            let Some(user) = self.counted_user(id) else {
                continue;
            };
            let range = at..at + 1;
            if range_of(&range).is_empty()
                || keys.iter().any(|(taken, _)| overlaps(taken, &range))
                || opening.iter().any(|link| overlaps(link, &range))
            {
                continue;
            }
            let name = called(user, self.drawing.community, self.drawing.store)
                .unwrap_or_else(tr::unknown_user);
            keys.push((range, self.person_key(at, user, name)));
        }
        // A chip's address is its tooltip, as a link's title is.
        let mut tips: Vec<(Range<usize>, String)> = links
            .iter()
            .zip(&chips)
            .filter(|(_, chip)| chip.is_some())
            .map(|(link, _)| (range_of(&link.runs), link.href.clone()))
            .collect();
        // What a right click finds: the links that open somewhere, and the tags of people.
        let mut pointed: Vec<(Range<usize>, PointedLink)> = Vec::new();
        // The chips a menu is offered on: those a concealed spoiler does not hide.
        let menu_chips: Vec<(Range<usize>, String)> = tips
            .iter()
            .filter(|(room, _)| !concealed_rooms.iter().any(|hidden| overlaps(hidden, room)))
            .cloned()
            .collect();
        for (link, target) in links.iter().zip(targets) {
            let range = range_of(&link.runs);
            if clicks.iter().any(|(taken, _)| overlaps(taken, &range)) {
                continue;
            }
            // A link opening outside the app is offered by the message's menu, as the web
            // client's `target="_blank"` links are; one opening in place is followed by a click.
            if let LinkTarget::External(_) = target {
                pointed.push((
                    range.clone(),
                    PointedLink {
                        target: target.clone(),
                        href: link.href.clone(),
                    },
                ));
            }
            match target {
                LinkTarget::Text => {}
                target @ (LinkTarget::SelfLink(_)
                | LinkTarget::Invite { .. }
                | LinkTarget::External(_)) => {
                    let opens = Clicked::Open {
                        target,
                        href: link.href.clone(),
                    };
                    if !range.is_empty() {
                        let name = said_of(&line.spoken, &spoken_spans, &link.runs);
                        let key = self.link_key(link.runs.start, name, opens.clone());
                        keys.push((link.runs.clone(), key));
                    }
                    clicks.push((range, opens));
                }
            }
        }
        // Read in the order of the text, each key between the words around it.
        keys.sort_by_key(|(runs, _)| runs.start);
        let mut parts: Vec<(Range<usize>, Part)> = Vec::new();
        let mut at = 0;
        let last = text.runs.len();
        let keyed = !keys.is_empty();
        for (runs, key) in keys
            .into_iter()
            .map(|(runs, key)| (runs, Some(key)))
            .chain(keyed.then_some((last..last, None)))
        {
            let before = at..runs.start;
            let words = said_of(&line.spoken, &spoken_spans, &before);
            if !words.trim().is_empty() {
                parts.push((range_of(&before), Part::Words(words.to_owned())));
            }
            if let Some(key) = key {
                parts.push((range_of(&runs), Part::Key(key)));
            }
            at = runs.end;
        }
        people.retain(|(range, _)| !clicks.iter().any(|(taken, _)| overlaps(taken, range)));
        let tagged: Rc<Cell<Option<UserId>>> = Rc::default();
        let right_to_left = line.settle_direction();
        let copied_as = line.copied_as();
        let Written {
            text: written,
            spoken,
            glyphs,
            after,
            saved,
            unseen: _,
            unspoken,
            mixed: _,
            apart: _,
        } = line;
        tips.extend(after);
        tips.extend(saved.clone().map(|room| (room, tr::saved::marker())));
        let written = SharedString::from(written);
        let measure = Measure {
            text: written.clone(),
            runs: runs.clone(),
        };
        let styled = StyledText::new(written.clone()).with_runs(runs);
        let layout = styled.layout().clone();
        let (ranges, actions): (Vec<_>, Vec<_>) = clicks.into_iter().unzip();
        let on_click = drawing.on_click.clone();
        let interactive =
            InteractiveText::new(ElementId::NamedInteger("text".into(), index as u64), styled)
                .on_click(ranges, move |at, window, cx| {
                    if let Some(action) = actions.get(at) {
                        on_click(action.clone(), window, cx);
                    }
                });
        let chip_menu = (!menu_chips.is_empty()).then(|| chip_menu(index, &layout, menu_chips));
        let line = div()
            .w_full()
            .when(right_to_left && !self.aligned, |line| line.text_right())
            .when_some(chip_menu, |line, menu| line.relative().child(menu))
            .map(|line| self.on_right_click(line, layout.clone(), pointed, &people, &tagged));
        // Each emoji is named on hover, as its picture's title is.
        tips.extend(glyphs.iter().map(|(room, glyph)| {
            let name = match glyph {
                Glyph::Unknown => tr::emoji::unknown(),
                Glyph::Blank { name } | Glyph::Picture { name, .. } => name.clone(),
            };
            (room.clone(), name)
        }));
        // What a concealed spoiler hides is not told of on hover either.
        tips.retain(|(room, _)| !concealed_rooms.iter().any(|hidden| overlaps(hidden, room)));
        // A finger hovers nothing, and held on the text is the message's.
        let interactive = if tips.is_empty() || crate::layout::touch_only() {
            interactive
        } else {
            interactive.tooltip(move |at, window, cx| {
                let (_, tip) = tips.iter().find(|(room, _)| room.contains(&at))?;
                Some(Tooltip::new(tip.clone()).build(window, cx))
            })
        };
        let selectable = |text: AnyElement| {
            let id = ElementId::NamedInteger("selectable-text".into(), index as u64);
            let text = drawing.selectable(
                id,
                &written,
                &layout,
                copied_as,
                concealed_rooms.clone(),
                text,
            );
            if boxes.is_empty() {
                text
            } else {
                // Under the text's selection, which the text draws itself.
                BoxedText::new(layout.clone(), boxes.clone(), text).into_any_element()
            }
        };
        let plain = glyphs.is_empty() && parts.is_empty() && saved.is_none() && !unspoken;
        if plain && self.heading.is_none() && !right_to_left {
            let drawn = self.tags_menu(
                line.child(selectable(interactive.into_any_element())),
                &people,
                &tagged,
            );
            return (drawn, measure);
        }
        let drawn = glyphs
            .into_iter()
            .filter(|(room, _)| {
                // An emoji in a concealed spoiler is concealed with it.
                !concealed_rooms.iter().any(|hidden| overlaps(hidden, room))
            })
            .map(|(room, glyph)| (room, glyph.draw(self.cx)))
            .chain(saved.map(|room| {
                let id = ElementId::Name(format!("saved-{}", drawing.message.0).into());
                (room, crate::message_actions::saved_bookmark(id, self.cx))
            }))
            .collect();
        let line = line.child(selectable(
            EmojiText::new(
                ElementId::NamedInteger("emoji-text".into(), index as u64),
                layout.clone(),
                interactive,
                drawn,
                spoken,
            )
            .with_parts(parts)
            .heading(self.heading)
            .right_to_left(right_to_left)
            .into_any_element(),
        ));
        (self.tags_menu(line, &people, &tagged), measure)
    }

    /// Where the text is: the community its tags name people as they are known in, and the
    /// channel of its message.
    fn place(&self) -> Place {
        Place {
            community: self.drawing.community,
            channel: self
                .drawing
                .store
                .message(self.drawing.message)
                .map(|message| message.channel_id),
        }
    }

    /// `line`, noting where a right click lands, for the menu that opens next to read: a link,
    /// for the message's menu ([`Drawing::pointed`]); someone's tag, for the line's own
    /// ([`Self::tags_menu`]), into `tagged`. Noted as the press is captured, since a menu inside
    /// the line ([`chip_menu`]'s) takes the press as it bubbles, and the menus around it open on
    /// it when that one has nothing to offer.
    fn on_right_click(
        &self,
        line: Div,
        layout: TextLayout,
        links: Vec<(Range<usize>, PointedLink)>,
        people: &[(Range<usize>, UserId)],
        tagged: &Rc<Cell<Option<UserId>>>,
    ) -> Div {
        let pointed = self.drawing.pointed.clone().filter(|_| !links.is_empty());
        if pointed.is_none() && people.is_empty() {
            return line;
        }
        let (people, tagged) = (people.to_vec(), tagged.clone());
        line.capture_any_mouse_down(move |event, _, _| {
            if event.button != MouseButton::Right {
                return;
            }
            let at = layout.index_for_position(event.position).ok();
            let within = |range: &Range<usize>| at.is_some_and(|at| range.contains(&at));
            if let Some(pointed) = &pointed {
                *pointed.borrow_mut() = links
                    .iter()
                    .find(|(range, _)| within(range))
                    .map(|(_, link)| link.clone());
            }
            tagged.set(
                people
                    .iter()
                    .find(|(range, _)| within(range))
                    .map(|(_, user)| *user),
            );
        })
    }

    /// `line`, opening on a right click on a tag the menu of whom it tags, as every control
    /// naming someone does (`ProfilePopover`); anywhere else, the press is left to the menu
    /// around it.
    fn tags_menu(
        &self,
        line: Div,
        people: &[(Range<usize>, UserId)],
        tagged: &Rc<Cell<Option<UserId>>>,
    ) -> AnyElement {
        let (Some(sync), Some((_, first))) = (self.drawing.sync, people.first()) else {
            return line.into_any_element();
        };
        let place = self.place();
        let (sync, tagged) = (sync.clone(), tagged.clone());
        line.named_context_menu(
            person_menu::label(&sync, *first, place),
            move |popup, window, cx| {
                let Some(user) = tagged.take() else {
                    return popup;
                };
                let popup = popup.accessibility_label(person_menu::label(&sync, user, place));
                person_menu::menu(popup, &sync, user, place, window, cx)
            },
        )
        .into_any_element()
    }

    /// What the keyboard and the pointer reach a tagged person by, as the TypeScript client's
    /// `UserMention` is reached: a button over their name, named as showing their card, that
    /// Enter, Space, or a click opens it by.
    fn person_key(&self, at: usize, user: UserId, name: String) -> MakeKey {
        let ring = self.cx.theme().ring;
        let open = self.drawing.sync.cloned().map(|sync| {
            let place = crate::profile_card::Place {
                community: self.drawing.community,
                channel: self.drawing.channel,
            };
            Rc::new(
                move |at: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                    crate::profile_card::open(&sync, user, place, at, window, cx)
                },
            )
        });
        Box::new(move |focus: FocusHandle| {
            let (on_click, on_key) = (open.clone(), open.clone());
            // Where the key lies, for a card opened from the keyboard to show beside.
            let placed: Rc<Cell<Bounds<Pixels>>> = Rc::default();
            let key_at = placed.clone();
            div()
                .id(("person-tag", at))
                .test_support()
                .size_full()
                .rounded_sm()
                .cursor_pointer()
                .track_focus(&focus.tab_stop(true))
                .role(Role::Button)
                .aria_label(tr::profile::show(&name))
                .focus_visible(|key| key.border_1().border_color(ring))
                .on_click(move |event, window, cx| {
                    if let Some(open) = &on_click {
                        open(crate::profile_card::at_click(event), window, cx);
                    }
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let keystroke = &event.keystroke;
                    if matches!(keystroke.key.as_str(), "enter" | "space")
                        && !keystroke.modifiers.modified()
                    {
                        if let Some(open) = &on_key {
                            open(key_at.get(), window, cx);
                        }
                        cx.stop_propagation();
                    }
                })
                .child(
                    canvas(move |bounds, _, _| placed.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .into_any_element()
        })
    }

    /// What the keyboard and assistive technology reach a link by, as a page's `<a>` is reached: a
    /// link over its text that Enter opens. The pointer presses the text under it, every line of
    /// it where it wraps.
    fn link_key(&self, at: usize, name: &str, opens: Clicked) -> MakeKey {
        let ring = self.cx.theme().ring;
        let name = SharedString::from(name.trim().to_owned());
        let on_click = self.drawing.on_click.clone();
        Box::new(move |focus: FocusHandle| {
            let (on_key, opened) = (on_click.clone(), opens.clone());
            div()
                .id(("link", at))
                .test_support()
                .size_full()
                .rounded_sm()
                .track_focus(&focus.tab_stop(true))
                .role(Role::Link)
                .aria_label(name)
                .focus_visible(|key| key.border_1().border_color(ring))
                .on_a11y_action(accesskit::Action::Click, move |_, window, cx| {
                    on_click(opens.clone(), window, cx)
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let keystroke = &event.keystroke;
                    if keystroke.key == "enter" && !keystroke.modifiers.modified() {
                        on_key(opened.clone(), window, cx);
                        cx.stop_propagation();
                    }
                })
                .into_any_element()
        })
    }

    /// The person a tag names, where the deployment counted it.
    fn counted_user(&self, id: &str) -> Option<UserId> {
        let user = UserId::from(uuid::Uuid::parse_str(id).ok()?);
        self.drawing.mentions.users.contains(&user).then_some(user)
    }

    /// Whether the deployment counted the tag (`Mention.tsx`'s `counts`).
    fn counts(&self, kind: MentionKind, id: &str) -> bool {
        let mentions = self.drawing.mentions;
        match kind {
            MentionKind::Everyone => mentions.everyone,
            MentionKind::User => self.counted_user(id).is_some(),
            MentionKind::Role => uuid::Uuid::parse_str(id)
                .is_ok_and(|role| mentions.roles.contains(&RoleId::from(role))),
        }
    }

    /// What the keyboard reaches a concealed spoiler by, as the TypeScript client's `Spoiler`
    /// is reached: a button over it, in the order of the text, that Enter, Space, or a click
    /// reveals it by.
    fn spoiler_key(&self, key: SpoilerKey) -> MakeKey {
        let on_click = self.drawing.on_click.clone();
        let ring = self.cx.theme().ring;
        Box::new(move |focus: FocusHandle| {
            let on_key = on_click.clone();
            div()
                .id(("spoiler", key.spoiler))
                .test_support()
                .size_full()
                .rounded_sm()
                .cursor_pointer()
                .track_focus(&focus.tab_stop(true))
                .role(Role::Button)
                .aria_label(tr::reveal_spoiler())
                .focus_visible(|key| key.border_1().border_color(ring))
                .on_click(move |_, window, cx| on_click(Clicked::Reveal(key), window, cx))
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let keystroke = &event.keystroke;
                    if matches!(keystroke.key.as_str(), "enter" | "space")
                        && !keystroke.modifiers.modified()
                    {
                        on_key(Clicked::Reveal(key), window, cx);
                        cx.stop_propagation();
                    }
                })
                .into_any_element()
        })
    }

    /// Writes what `run` shows into `line`.
    fn write(&mut self, run: &Run, line: &mut Written) {
        let shown = match &run.piece {
            Piece::Text(text) | Piece::Code(text) => text.clone(),
            Piece::Break => "\n".to_owned(),
            Piece::Mention { kind, id, text } => {
                let name = self.tag_shown(*kind, id, text);
                line.name(&name, &name);
                return;
            }
            Piece::CustomEmoji { id, .. } => {
                let drawing = self.drawing;
                let glyph = match (uuid::Uuid::parse_str(id), drawing.sync) {
                    (Ok(id), Some(sync)) => Glyph::of(
                        CustomEmojiId::from(id),
                        drawing.community,
                        drawing.store,
                        sync,
                        drawing.loopback,
                    ),
                    _ => Glyph::Unknown,
                };
                let len = *self
                    .room
                    .get_or_insert_with(|| custom_emoji::room_len(&fonts::text(self.cx), self.cx));
                let room = custom_emoji::write_room(&mut line.text, len);
                line.spoken.push_str(&glyph.spoken());
                line.glyphs.push((room, glyph));
                return;
            }
            Piece::FootnoteReference { number } => superscript(*number),
            Piece::AfterText => {
                for mark in self.after {
                    line.text.push(' ');
                    match mark {
                        AfterMark::Words { text, tip } => {
                            let room = line.held(APART_AS_WRITTEN, text);
                            line.spoken.push(' ');
                            line.spoken.push_str(text);
                            line.after.push((room, tip.clone()));
                        }
                        AfterMark::Saved => {
                            let len = *self.room.get_or_insert_with(|| {
                                custom_emoji::room_len(&fonts::text(self.cx), self.cx)
                            });
                            line.saved = Some(custom_emoji::write_room(&mut line.text, len));
                            line.spoken.push(' ');
                            line.spoken.push_str(&tr::saved::marker());
                        }
                        // A no-break space holds the time together as the line wraps.
                        AfterMark::Time(time) => {
                            let shown = time.shown.replace(' ', "\u{a0}");
                            let room = line.held(APART_AS_WRITTEN, &shown);
                            if time.visible {
                                line.after.push((room, time.full.clone()));
                            } else {
                                line.unseen = Some(room);
                            }
                            line.unspoken = true;
                        }
                    }
                }
                return;
            }
        };
        line.text.push_str(&shown);
        line.spoken.push_str(&shown);
    }

    fn tag_shown(&self, kind: MentionKind, id: &str, text: &str) -> String {
        let drawing = self.drawing;
        tag_shown(
            kind,
            id,
            text,
            drawing.store,
            drawing.community,
            drawing.sync,
        )
    }

    /// The colour a tag is drawn in (`Mention`): a person's name colour where the message is,
    /// a role's own; `None` for a tag of everyone, or of someone or a role without one.
    fn mention_color(&self, kind: MentionKind, id: &str) -> Option<Hsla> {
        let sync = self.drawing.sync?;
        let id = uuid::Uuid::parse_str(id).ok()?;
        match kind {
            MentionKind::Everyone => None,
            MentionKind::User => {
                name_color(sync, UserId::from(id), self.drawing.community, self.cx)
            }
            MentionKind::Role => {
                let hue = self.drawing.store.role(RoleId::from(id))?.hue;
                role_color(sync, hue, self.cx)
            }
        }
    }

    /// What is drawn behind `run`, which lies at `range`: inline code, a tag counted, and a link
    /// drawn as a `chip`.
    fn run_box(&self, run: &Run, range: Range<usize>, chip: bool) -> Option<TextBox> {
        let tokens = self.cx.tokens();
        let tag = if let Piece::Mention { kind, id, .. } = &run.piece {
            self.counts(*kind, id)
        } else {
            false
        };
        if chip || tag {
            Some(TextBox::chip(range, tokens))
        } else if matches!(run.piece, Piece::Code(_)) {
            Some(TextBox::code(range, tokens))
        } else {
            None
        }
    }

    fn run_style(&self, run: &Run, len: usize, marks: Marks) -> TextRun {
        let Marks { link, chip, hidden } = marks;
        let theme = self.cx.theme();
        let Style {
            emphasis,
            strong,
            strikethrough,
        } = run.style;
        let code = matches!(run.piece, Piece::Code(_));
        let mention = match &run.piece {
            Piece::Mention { kind, id, .. } => self.counts(*kind, id),
            _ => false,
        };
        let emoji = matches!(run.piece, Piece::CustomEmoji { .. });
        let after = matches!(run.piece, Piece::AfterText);
        let mut font = if code {
            fonts::code(self.cx)
        } else {
            fonts::text(self.cx)
        };
        font.weight = if strong {
            bolder(self.weight)
        } else {
            self.weight
        };
        if emphasis {
            font.style = FontStyle::Italic;
        }
        let mut color = self.ink;
        if link {
            color = theme.link;
        }
        // A tag counted is a chip, as a link to a place in the app is.
        if chip || mention {
            let tokens = self.cx.tokens();
            font.weight = FontWeight::MEDIUM;
            color = tokens.accent_strong.into();
        }
        // A tag counted is in the colour of whom it tags, where they have one (`UserMention`).
        if mention && let Piece::Mention { kind, id, .. } = &run.piece {
            color = self.mention_color(*kind, id).unwrap_or(color);
        }
        if after {
            color = self.cx.tokens().ink_faint.into();
        }
        // A concealed spoiler is a solid block ([`TextBox::spoiler`]). Its text is in no colour,
        // not the block's: an emoji is drawn in its own colours in a run of any other.
        if hidden {
            color = transparent_black();
        }
        TextRun {
            len,
            font,
            color,
            background_color: None,
            // An emoji's room is drawn over by its picture, which no line crosses.
            underline: (link && !chip && !hidden && !emoji).then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: (strikethrough && !emoji).then(|| StrikethroughStyle {
                thickness: px(1.),
                color: Some(color),
            }),
            spacing: if code {
                text_boxes::CODE_EDGES
            } else {
                RunSpacing::default()
            },
        }
    }
}

/// What a run lies in, besides its own style.
#[derive(Clone, Copy)]
struct Marks {
    link: bool,
    /// A link drawn as a chip ([`Chip`]).
    chip: bool,
    hidden: bool,
}

/// What a right click or a long press on a chip of the line `index` offers (`SelfLink`'s menu):
/// to copy its address, or open it as an ordinary link would. Laid over the line, after its
/// text, so its long press is taken before the text's tooltip or selection takes it; elsewhere
/// on the line it offers nothing, and the press reaches what holds the line.
fn chip_menu(
    index: usize,
    layout: &TextLayout,
    chips: Vec<(Range<usize>, String)>,
) -> impl IntoElement {
    let layout = layout.clone();
    let chip_at = Rc::new(move |position: Point<Pixels>| {
        let at = layout.index_for_position(position).ok()?;
        chips
            .iter()
            .find(|(room, _)| room.contains(&at))
            .map(|(_, href)| href.clone())
    });
    // Where a long press began, which the menu is built for after it.
    let pressed: Rc<Cell<Option<Point<Pixels>>>> = Rc::default();
    let claims = {
        let (chip_at, pressed) = (chip_at.clone(), pressed.clone());
        move |position: Point<Pixels>, _: &Window, _: &App| {
            let claimed = chip_at(position).is_some();
            if claimed {
                pressed.set(Some(position));
            }
            claimed
        }
    };
    div()
        .id(ElementId::NamedInteger("chip-menu".into(), index as u64))
        .test_support()
        .absolute()
        .inset_0()
        .named_context_menu(tr::self_links::options(), move |menu, window, cx| {
            let held = pressed.take();
            if held.is_some() {
                crate::hold::feel_press(cx);
            }
            let at = held.unwrap_or_else(|| window.mouse_position());
            let Some(href) = chip_at(at) else {
                return menu;
            };
            let copied = href.clone();
            menu.item(
                PopupMenuItem::new(tr::self_links::copy_link())
                    .icon(Icon::Copy)
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        window.push_notification(
                            Notification::new().message(tr::self_links::copied_link()),
                            cx,
                        );
                    }),
            )
            .item(
                PopupMenuItem::new(tr::self_links::open_original())
                    .icon(Icon::ArrowSquareOut)
                    .on_click(move |_, _, cx| match message_link_url(&href) {
                        Some(url) => cx.open_url(&url),
                        None => log::info!("not opening a link that is not a web page"),
                    }),
            )
        })
        .claims_long_press(claims)
}

/// `chip`, a chip's run, cut where `skeleton` lies in it, which is drawn as a solid block.
fn skeleton_runs(chip: TextRun, skeleton: Range<usize>, cx: &App) -> Vec<TextRun> {
    let block = cx.theme().skeleton;
    [
        (0..skeleton.start, None),
        (skeleton.clone(), Some(block)),
        (skeleton.end..chip.len, None),
    ]
    .into_iter()
    .filter(|(room, _)| !room.is_empty())
    .map(|(room, block)| TextRun {
        len: room.len(),
        color: block.unwrap_or(chip.color),
        background_color: block,
        ..chip.clone()
    })
    .collect()
}

/// `after`, the run of the marks after a line's text, with `unseen`, a [`GroupTime`] that is not
/// visible, drawn in no colour where it keeps its room.
fn unseen_runs(after: TextRun, unseen: Range<usize>) -> Vec<TextRun> {
    [
        (0..unseen.start, after.color),
        (unseen.clone(), transparent_black()),
        (unseen.end..after.len, after.color),
    ]
    .into_iter()
    .filter(|(room, _)| !room.is_empty())
    .map(|(room, color)| TextRun {
        len: room.len(),
        color,
        ..after.clone()
    })
    .collect()
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// What is read out of `runs` of a line: `spans` are where each run's words lie in `spoken`.
fn said_of<'a>(spoken: &'a str, spans: &[Range<usize>], runs: &Range<usize>) -> &'a str {
    match spans.get(runs.clone()) {
        Some([first, .., last]) => &spoken[first.start..last.end],
        Some([only]) => &spoken[only.clone()],
        Some([]) | None => "",
    }
}

/// `number` in superscript digits, as a footnote reference reads.
fn superscript(number: usize) -> String {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    number
        .to_string()
        .chars()
        .filter_map(|digit| digit.to_digit(10))
        .map(|digit| DIGITS[digit as usize])
        .collect()
}

/// The weight of `strong` text in what is set at `weight`: CSS's `bolder`, which a browser's
/// `strong` and `b` are drawn at. A face whose weights end below the answer draws its heaviest, as
/// the font's `wght` axis is clamped (900 in a heading is Inclusive Sans's 700).
fn bolder(weight: FontWeight) -> FontWeight {
    match weight.0 {
        w if w < 350. => FontWeight::NORMAL,
        w if w < 550. => FontWeight::BOLD,
        w if w < 900. => FontWeight::BLACK,
        _ => weight,
    }
}

#[cfg(test)]
mod tests {
    use super::{Drawing, FontWeight, NO_MENTIONS, Written, body, bolder};
    use crate::custom_emoji::{self, Glyph};
    use crate::message_text::MessageText;
    use crate::selectable::tests::headless;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::store::RecordStore;
    use aspen_client_markup::{KnownHosts, parse};
    use aspen_wire::MessageId;
    use gpui_kit::base::{TextSelection, TextSelectionLayer, TextSelectionRun};
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
    use gpui_kit::{
        AppContext as _, Bounds, Context, IntoElement, MouseButton, ParentElement as _, Render,
        Styled as _, StyledText, Window, accesskit, div, point, px, size,
    };
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};
    use std::ops::Range;
    use std::rc::Rc;

    /// `words` around the names "@Kate" and "@أحمد", side by side, in a line that is `mixed`.
    fn named(words: [&str; 2], mixed: bool) -> (Written, bool) {
        let mut line = Written {
            mixed,
            ..Written::default()
        };
        for (piece, name) in [(words[0], "@Kate"), (" ", "@أحمد")] {
            line.text.push_str(piece);
            line.spoken.push_str(piece);
            line.name(name, name);
        }
        line.text.push_str(words[1]);
        line.spoken.push_str(words[1]);
        let right_to_left = line.settle_direction();
        (line, right_to_left)
    }

    #[test]
    fn names_are_held_apart_in_their_lines_direction() {
        let (line, right_to_left) = named(["مرحبا ", ""], true);
        assert!(right_to_left);
        assert_eq!(
            line.text,
            "مرحبا \u{2067}@Kate\u{2069} \u{2067}@أحمد\u{2069}"
        );
        // The author's words decide the direction, not a name that comes first.
        let (line, right_to_left) = named(["", " hello"], true);
        assert!(!right_to_left);
        assert_eq!(
            line.text,
            "\u{2066}@Kate\u{2069} \u{2066}@أحمد\u{2069} hello"
        );
        let (_, right_to_left) = named(["", " مرحبا"], true);
        assert!(right_to_left);
    }

    #[test]
    fn what_holds_names_apart_is_neither_copied_nor_read_out() {
        let (line, _) = named(["مرحبا ", "!"], true);
        assert_eq!(line.spoken, "مرحبا @Kate @أحمد!");
        assert!(line.unspoken);
        assert_eq!(copied(&line, 0..line.text.len()), line.spoken);
        // From within the first name to within the second.
        let at = |name: &str| line.text.find(name).unwrap();
        assert_eq!(copied(&line, at("ate")..at("حمد")), "ate @أ");
    }

    #[test]
    fn a_custom_emoji_is_copied_as_its_name() {
        let mut line = Written::default();
        for (words, glyph) in [
            (
                "a ",
                Glyph::Picture {
                    name: "aspen".to_owned(),
                    src: String::new(),
                },
            ),
            (
                " b ",
                Glyph::Blank {
                    name: "leaf".to_owned(),
                },
            ),
            (" c ", Glyph::Unknown),
        ] {
            line.text.push_str(words);
            let room = custom_emoji::write_room(&mut line.text, 3);
            line.glyphs.push((room, glyph));
        }
        line.text.push_str(" d");
        assert_eq!(copied(&line, 0..line.text.len()), "a :aspen: b :leaf: c  d");
        // From within the first's room to before the second's.
        let (first, second) = (line.glyphs[0].0.clone(), line.glyphs[1].0.clone());
        let space = line.text[first.clone()].chars().next().unwrap().len_utf8();
        assert_eq!(
            copied(&line, first.start + space..second.start),
            ":aspen: b "
        );
        assert_eq!(copied(&line, 0..first.start), "a ");
        assert_eq!(copied(&line, first.end..second.start), " b ");
    }

    /// What copying a selection of `range` of the line gives.
    fn copied(line: &Written, range: Range<usize>) -> String {
        let layout = StyledText::new("").layout().clone();
        TextSelectionRun::new(line.text.clone(), layout, Bounds::default())
            .copying_as(line.copied_as().into())
            .copied(range)
    }

    #[test]
    fn a_line_all_in_one_direction_holds_nothing_apart() {
        let (line, _) = named(["Hello ", "!"], false);
        assert_eq!(line.text, line.spoken);
        assert!(line.apart.is_empty() && !line.unspoken);
    }

    struct Message(&'static str);

    impl Render for Message {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let drawing = Drawing {
                message: MessageId::from(uuid::Uuid::nil()),
                store: &RecordStore::new(Rc::new(|| 0)),
                community: None,
                hosts: &KnownHosts::default(),
                revealed: &HashSet::new(),
                on_click: Rc::new(|_, _, _| {}),
                sync: None,
                loopback: false,
                text: MessageText::plain(cx),
                mentions: &NO_MENTIONS,
                channel: None,
                pointed: None,
                selectable: true,
                links: true,
            };
            div().size_full().child(TextSelectionLayer).child(body(
                &parse(self.0),
                self.0,
                &drawing,
                cx,
            ))
        }
    }

    /// What assistive technology meets of a message saying `source`, in order: each node's role
    /// and what it says, in from what it is in.
    fn read(source: &'static str) -> Vec<String> {
        let mut cx = headless();
        let window = cx
            .open_window(size(px(600.), px(600.)), move |_, cx| {
                cx.new(|_| Message(source))
            })
            .unwrap();
        let last = Rc::new(RefCell::new(None));
        let held = last.clone();
        cx.update_window(window.into(), |_, window, cx| {
            let attached = window.attach_a11y_adapter(move |callbacks| {
                (callbacks.activation)();
                Box::new(move |update| *held.borrow_mut() = Some(update))
            });
            assert!(attached, "the window takes an adapter");
            window.refresh();
            let _ = window.draw(cx);
        })
        .unwrap();
        let update: accesskit::TreeUpdate = last.take().expect("a frame's tree");
        let nodes: HashMap<_, _> = update.nodes.into_iter().collect();
        let mut lines = Vec::new();
        let mut left = vec![(accesskit::NodeId(0), 0)];
        while let Some((id, depth)) = left.pop() {
            let node = &nodes[&id];
            if node.is_hidden() {
                continue;
            }
            if depth > 0 {
                let said = node.label().or(node.value()).unwrap_or_default();
                let line = format!("{}{:?} {said}", "  ".repeat(depth - 1), node.role());
                lines.push(line.trim_end().to_owned());
            }
            left.extend(
                node.children()
                    .iter()
                    .rev()
                    .map(|child| (*child, depth + 1)),
            );
        }
        lines
    }

    #[::core::prelude::v1::test]
    fn a_line_is_read_through_its_links_and_spoilers_in_order() {
        assert_eq!(
            read("see <https://example.com/release>: ||it is green||."),
            [
                "Paragraph",
                "  Label see",
                "  Link https://example.com/release",
                "  Label :",
                "  Button Spoiler, activate to reveal",
                "  Label .",
            ],
            "what a spoiler hides is not among it"
        );
        assert_eq!(read("no more than **words**"), ["Label no more than words"]);
    }

    /// The `selection` driver reads the same from the picture drawn.
    #[::core::prelude::v1::test]
    fn a_selection_takes_nothing_a_concealed_spoiler_hides() {
        let mut cx = headless();
        let source = "Ahead ||**words** \u{1f98a} and <https://example.com/>|| behind \u{1f98a}.";
        let window = cx
            .open_window(size(px(800.), px(100.)), move |_, cx| {
                cx.new(|_| Message(source))
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            let _ = window.draw(cx);
            let [spoiler] = &window.find_all_by_label(&tr::reveal_spoiler())[..] else {
                panic!("one spoiler");
            };
            let block = spoiler.bounds();
            for (from, to, copied) in [
                (px(1.), px(799.), "Ahead  behind \u{1f98a}."),
                (px(1.), block.center().x, "Ahead "),
                (block.left() + px(4.), block.right() - px(4.), ""),
            ] {
                window.pointer_down(point(from, block.center().y), MouseButton::Left, cx);
                window.pointer_move(point(to, block.center().y), Some(MouseButton::Left), cx);
                let _ = window.draw(cx);
                assert_eq!(TextSelection::selected_text(window, cx), copied);
                let scale = window.scale_factor();
                let emoji = window.painted_pictures();
                assert!(!emoji.is_empty(), "the emoji after the spoiler");
                for emoji in emoji {
                    let left = emoji.bounds.origin.x.as_f32() / scale;
                    assert!(
                        left > block.right().as_f32(),
                        "an emoji at {left} in {block:?}"
                    );
                }
                window.pointer_up(point(to, block.center().y), MouseButton::Left, cx);
            }
        })
        .unwrap();
    }

    #[::core::prelude::v1::test]
    fn headings_lists_quotes_and_code_are_read_as_what_they_are() {
        assert_eq!(
            read("## Changes\n\n> quoted\n\n- one\n- two\n\n3. third\n\n---\n\n```\nlet a;\n```"),
            [
                "Heading Changes",
                "Blockquote",
                "  Label quoted",
                "List",
                "  ListItem",
                "    Label one",
                "  ListItem",
                "    Label two",
                "List",
                "  ListItem",
                "    Label 3.",
                "    Label third",
                "Splitter",
                "ScrollView",
                "  Code let a;",
            ]
        );
    }

    /// CSS Fonts 4's table for `bolder`, at each of its edges.
    #[::core::prelude::v1::test]
    fn strong_is_bolder_than_what_holds_it() {
        for (held, strong) in [
            (100., 400.),
            (349., 400.),
            (350., 700.),
            (400., 700.),
            (549., 700.),
            (550., 900.),
            (600., 900.),
            (700., 900.),
            (899., 900.),
            (900., 900.),
            (950., 950.),
        ] {
            assert_eq!(bolder(FontWeight(held)), FontWeight(strong), "{held}");
        }
    }
}
