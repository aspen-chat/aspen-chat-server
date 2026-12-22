//! A message listed out of its channel (`ListedMessage.tsx`): a channel's pins, saved messages,
//! and the activity feed. Each row shows its author's picture and name, when it was sent, where
//! (when the list spans channels), a way to go to it, the row's own actions, and the message
//! drawn as its channel draws it: its text, tags, pictures, files, poll, and link cards. A
//! message by someone the reader blocked is not quoted. Right-clicking a row offers the same by
//! name (`ListedMessageMenu`), with copying its text and its link.
//!
//! [`Bodies`] keeps what the reader did to the bodies a view lists (spoilers revealed, players
//! started, the gallery open), as a conversation keeps its own.

mod stops;

pub use stops::{RowStops, item, stop_at};

use crate::attachments::{self, MediaAction, MediaDrawing, MessageMenu, OnMedia};
use crate::avatar::{AvatarSize, avatar};
use crate::blocking::hidden_message;
use crate::embed::{self, BrowserView};
use crate::gallery::Gallery;
use crate::heard::{Teller, joined};
use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::link_cards::{self, CardDrawing, OnPlayCard, OnRevealCard};
use crate::markdown::{self, Clicked, Drawing, OnClick, SpoilerKey};
use crate::media::{Arrived, Media, Waits};
use crate::message_end::{Ending, Tail};
use crate::message_text::{self, MessageText};
use crate::named_menu::NamedContextMenu as _;
use crate::navigate::{self, Navigate};
use crate::person_chip::{name_on_the_way, on_the_way};
use crate::replies::person_name;
use crate::theme::ActiveTokens as _;
use crate::tip::Tip as _;
use crate::waiting;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::media::Picture;
use aspen_client_core::route::Destination;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_markup::links::message_url;
use aspen_client_markup::{Document, KnownHosts};
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{AttachmentId, CommunityId, MessageId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// What the reader did to the bodies of the messages one view lists, and the gallery they
/// opened from one. A view draws each body through [`Bodies::body`], and draws the entity
/// itself after its content, which lays the gallery over the window while it is open.
pub struct Bodies {
    this: WeakEntity<Bodies>,
    sync: Sync,
    io: Io,
    navigate: Navigate,
    hosts: KnownHosts,
    loopback: bool,
    on_click: OnClick,
    documents: RefCell<HashMap<MessageId, (String, Rc<Document>)>>,
    revealed: HashSet<SpoilerKey>,
    revealed_files: HashMap<MessageId, HashSet<AttachmentId>>,
    revealed_cards: HashMap<MessageId, HashSet<String>>,
    players: HashMap<MessageId, HashMap<String, Entity<BrowserView>>>,
    waits: Waits,
    gallery: Option<Entity<Gallery>>,
    _arrivals: Subscription,
}

impl Bodies {
    pub fn new(sync: Sync, io: Io, navigate: Navigate, cx: &mut Context<Self>) -> Self {
        Media::install(&io, cx);
        let arrivals = Media::global(cx).arrivals().clone();
        let arrivals = cx.subscribe(&arrivals, |bodies, _, Arrived(url), cx| {
            if !bodies.waits.arrived(url).is_empty() {
                cx.notify();
            }
        });
        let this = cx.entity().downgrade();
        let clicked = this.clone();
        let on_click: OnClick = Rc::new(move |clicked_on, window, cx| {
            let _ = clicked.update(cx, |bodies, cx| bodies.clicked(clicked_on, window, cx));
        });
        Bodies {
            this,
            hosts: sync.known_hosts(),
            loopback: sync.client().loopback_plain_text(),
            sync,
            io,
            navigate,
            on_click,
            documents: RefCell::default(),
            revealed: HashSet::new(),
            revealed_files: HashMap::new(),
            revealed_cards: HashMap::new(),
            players: HashMap::new(),
            waits: Waits::default(),
            gallery: None,
            _arrivals: arrivals,
        }
    }

    fn clicked(&mut self, clicked: Clicked, window: &mut Window, cx: &mut Context<Self>) {
        match clicked {
            Clicked::Reveal(key) => {
                self.revealed.insert(key);
                cx.notify();
            }
            Clicked::Open { target, href } => {
                let homes = self.sync.home_names();
                let navigate = self.navigate.clone();
                window.defer(cx, move |window, cx| {
                    navigate::follow(target, &href, &homes, &navigate, window, cx)
                });
            }
        }
    }

    fn media(
        &mut self,
        message: MessageId,
        action: MediaAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            MediaAction::Reveal(attachment) => {
                self.revealed_files
                    .entry(message)
                    .or_default()
                    .insert(attachment);
                cx.notify();
            }
            MediaAction::View { pictures, at } => {
                self.open_gallery(message, pictures, at, window, cx)
            }
            // A listed body offers no removing: that is done from the message in its channel.
            MediaAction::Remove { .. } => {}
        }
    }

    fn open_gallery(
        &mut self,
        message: MessageId,
        pictures: Rc<Vec<Picture>>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let revealed = self
            .revealed_files
            .get(&message)
            .cloned()
            .unwrap_or_default();
        let (on_close, on_reveal) = (self.this.clone(), self.this.clone());
        let before = window.focused(cx);
        let gallery = cx.new(|cx| {
            Gallery::new(
                pictures,
                at,
                revealed,
                Rc::new(move |window, cx| {
                    let _ = on_close.update(cx, |bodies, cx| {
                        bodies.gallery = None;
                        cx.notify();
                    });
                    if let Some(before) = &before {
                        window.focus(before, cx);
                    }
                }),
                Rc::new(move |attachment, _, cx| {
                    let _ = on_reveal.update(cx, |bodies, cx| {
                        bodies
                            .revealed_files
                            .entry(message)
                            .or_default()
                            .insert(attachment);
                        cx.notify();
                    });
                }),
                cx,
            )
        });
        let focus = gallery.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        self.gallery = Some(gallery);
        cx.notify();
    }

    fn document(&self, message: &Message) -> Rc<Document> {
        let mut documents = self.documents.borrow_mut();
        if let Some((content, document)) = documents.get(&message.id)
            && *content == message.content
        {
            return document.clone();
        }
        let document = Rc::new(aspen_client_markup::parse(&message.content));
        documents.insert(message.id, (message.content.clone(), document.clone()));
        document
    }

    fn card_callbacks(&self, id: MessageId) -> (OnRevealCard, OnPlayCard) {
        let this = self.this.clone();
        let on_reveal: OnRevealCard = Rc::new(move |url, _, cx| {
            let _ = this.update(cx, |bodies, cx| {
                bodies.revealed_cards.entry(id).or_default().insert(url);
                cx.notify();
            });
        });
        let this = self.this.clone();
        let on_play: OnPlayCard = Rc::new(move |play, _, cx| {
            let _ = this.update(cx, |bodies, cx| {
                let player = embed::player(play.src, play.title, play.outside, cx);
                bodies
                    .players
                    .entry(id)
                    .or_default()
                    .insert(play.url, player);
                cx.notify();
            });
        });
        (on_reveal, on_play)
    }

    /// `message` drawn as its channel draws it, `column` logical pixels wide: its text as
    /// Markdown with its tags (left out where it is only links to pictures, which show alone),
    /// its poll, its pictures and files, and cards for its links, with the reader's saved mark
    /// after whatever it ends with.
    pub fn body(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        column: f32,
        store: &RecordStore,
        cx: &App,
    ) -> AnyElement {
        let id = message.id;
        let media = attachments::contents(message, store, Some(&self.sync), self.loopback);
        let poll = message
            .poll
            .filter(|_| message.kind == MessageKind::Poll)
            .map(|poll| {
                let this = self.this.clone();
                crate::polls::card(
                    poll,
                    &self.sync,
                    Rc::new(move |cx| {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }),
                )
            });
        let this = self.this.clone();
        let on_media: OnMedia = Rc::new(move |action, window, cx| {
            let _ = this.update(cx, |bodies, cx| bodies.media(id, action, window, cx));
        });
        let no_actions: MessageMenu = Rc::new(|menu| menu);
        let (no_files, no_cards, no_players) = (HashSet::new(), HashSet::new(), HashMap::new());
        let files = attachments::draw(
            &MediaDrawing {
                message,
                io: &self.io,
                column,
                revealed: self.revealed_files.get(&id).unwrap_or(&no_files),
                may_remove: false,
                on_media,
                message_menu: no_actions,
                more_actions: None,
                waits: &self.waits,
                ids: crate::copy_id::on(&self.sync),
                #[cfg(calls)]
                owner: self.this.clone().into(),
                #[cfg(calls)]
                output: crate::sounds::media_output(&self.sync),
            },
            &media,
            cx,
        );
        let (on_reveal, on_play) = self.card_callbacks(id);
        let cards = link_cards::cards(
            &CardDrawing {
                message: id,
                column,
                revealed: self.revealed_cards.get(&id).unwrap_or(&no_cards),
                on_reveal,
                playing: self.players.get(&id).unwrap_or(&no_players),
                on_play,
                waits: &self.waits,
            },
            &media.cards,
            cx,
        );
        // Listed, a saved message carries its mark after its end on a touch screen too, as
        // `ListedMessage`'s `MessageBody` does.
        let tail = Tail::new(
            id,
            Ending::of(!cards.is_empty(), files.is_some(), false, poll.is_some()),
        )
        .saved(store.is_saved(id));
        let after = tail.after_text();
        let text = (!media.picture_only).then(|| {
            let drawing = Drawing {
                message: id,
                store,
                community,
                hosts: &self.hosts,
                revealed: &self.revealed,
                on_click: self.on_click.clone(),
                sync: Some(&self.sync),
                loopback: self.loopback,
                text: MessageText::current(cx),
                mentions: &message.mentions,
                channel: Some(message.channel_id),
                pointed: None,
                selectable: true,
                links: markdown::vouched(store, message.author),
            };
            let body = div()
                .w_full()
                .text_size(message_text::BODY)
                .child(markdown::body_after(
                    &self.document(message),
                    &message.content,
                    &drawing,
                    &after,
                    cx,
                ))
                .into_any_element();
            match message.kind {
                MessageKind::Warning => {
                    crate::manage::warning::framed(message, &self.sync, body, cx)
                }
                MessageKind::Standard
                | MessageKind::Poll
                | MessageKind::PollClosed
                | MessageKind::Command
                | MessageKind::ThreadEcho
                | MessageKind::Call
                | MessageKind::MissedCall
                | MessageKind::MemberJoined
                | MessageKind::CommunityGrew
                | MessageKind::Unrecognized => body,
            }
        });
        let poll = poll.map(|poll| tail.place(Ending::Poll, poll.into_any_element(), true, cx));
        let files = files.map(|files| tail.place(Ending::Media, files, false, cx));
        let mut cards = cards;
        if let Some(last) = cards.pop() {
            cards.push(tail.place(Ending::Cards, last, true, cx));
        }
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .children(text)
            .children(poll)
            .children(files)
            .when(!cards.is_empty(), |body| {
                body.child(v_flex().gap_1().children(cards))
            })
            .into_any_element()
    }

    /// `message` as assistive technology is told it (`crate::heard`), with its spoilers as the
    /// reader left them here.
    pub fn heard(
        &self,
        message: &Message,
        community: Option<CommunityId>,
        store: &RecordStore,
    ) -> String {
        Teller {
            store,
            sync: &self.sync,
            community,
            hosts: &self.hosts,
            revealed: &self.revealed,
            revealed_files: self.revealed_files.get(&message.id),
            loopback: self.loopback,
            time: &|at| i18n::date_time(self.io.local_time(at)),
            document: &|message| self.document(message),
        }
        .heard(message)
        .whole()
    }

    /// Forgets what was done to messages no longer listed.
    pub fn retain(&mut self, listed: &HashSet<MessageId>) {
        self.documents
            .get_mut()
            .retain(|message, _| listed.contains(message));
        self.revealed_files
            .retain(|message, _| listed.contains(message));
        self.revealed_cards
            .retain(|message, _| listed.contains(message));
        self.players.retain(|message, _| listed.contains(message));
        self.waits.retain(|message| listed.contains(message));
    }
}

impl Render for Bodies {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The gallery lies over the whole window, drawn after everything else.
        div().children(self.gallery.clone().map(|gallery| {
            deferred(anchored().position(point(px(0.), px(0.))).child(gallery)).with_priority(1)
        }))
    }
}

/// Reads the messages a list names and the store lacks, each once however often it is drawn
/// (`useMessageOnDemand`).
pub struct OnDemand {
    sync: Sync,
    asked: RefCell<Asked>,
}

/// The messages a view asked for on its own, so each is asked for once, until a bootstrap lets
/// the store's messages go and they are to be asked for again.
#[derive(Default)]
pub struct Asked {
    messages: HashSet<MessageId>,
    /// The store's count of bootstraps when they were asked for.
    bootstraps: u64,
}

impl Asked {
    /// Whether `message`, which `store` lacks, is yet to be asked for; it is noted as asked for.
    pub fn first(&mut self, message: MessageId, store: &RecordStore) -> bool {
        if self.bootstraps != store.bootstraps() {
            self.bootstraps = store.bootstraps();
            self.messages.clear();
        }
        self.messages.insert(message)
    }
}

impl OnDemand {
    pub fn new(sync: Sync) -> OnDemand {
        OnDemand {
            sync,
            asked: RefCell::default(),
        }
    }

    /// The message `id` as the store holds it; one the store lacks is read once, and one the
    /// deployment says is gone or not the reader's is `Err(())`, which leaves its list.
    pub fn held<'a>(
        &self,
        store: &'a RecordStore,
        id: MessageId,
        cx: &App,
    ) -> Result<Option<&'a Message>, ()> {
        if let Some(message) = store.message(id) {
            return Ok(Some(message));
        }
        if store.missing(Missing::Message(id)) {
            return Err(());
        }
        if self.asked.borrow_mut().first(id, store) {
            let sync = self.sync.clone();
            cx.spawn(async move |_| {
                if let Err(error) = sync.load_message(id).await {
                    log::warn!("reading a listed message failed: {error}");
                }
            })
            .detach();
        }
        Ok(None)
    }
}

/// What a row's action, or its way to the message, runs.
pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// Something a listed row does, offered as an icon button beside its way to the message and,
/// by name, in its menu (`IconAction` inside `ActionsAsMenuItems`).
#[derive(Clone)]
pub struct RowAction {
    pub id: SharedString,
    pub label: SharedString,
    pub icon: Icon,
    pub run: Run,
}

impl RowAction {
    pub fn button(&self) -> Button {
        let run = self.run.clone();
        Button::new(self.id.clone())
            .ghost()
            .around(self.icon, 16., 2.)
            .accessibility_label(self.label.clone())
            .tooltip(self.label.clone())
            .on_click(move |_, window, cx| run(window, cx))
    }

    pub fn item(&self) -> PopupMenuItem {
        let run = self.run.clone();
        PopupMenuItem::new(self.label.clone())
            .icon(self.icon)
            .on_click(move |_, window, cx| run(window, cx))
    }
}

/// One listed message.
pub struct Listed<'a> {
    pub id: MessageId,
    /// `None` while it is on its way, drawn in skeleton.
    pub message: Option<&'a Message>,
    /// The community its names and tags are read in; `None` in a DM.
    pub community: Option<CommunityId>,
    /// The line naming where it was said, when the list spans channels.
    pub place: Option<String>,
    /// Where going to it leads.
    pub go: Option<Destination>,
    /// Run before going to it, as a popover the list is in closes.
    pub on_go: Option<Run>,
    pub actions: Vec<RowAction>,
    /// Whether it carries the unread mark before its author's name.
    pub unread: bool,
    /// The width its pictures and cards are drawn within.
    pub column: f32,
    /// Its focus among its list's rows (`RowStops::focus_of`), where the list is one stop of Tab
    /// and the row's link and actions are stops only while focus is in it; `None` where they are
    /// stops always, or else the row itself is.
    pub focus: Option<FocusHandle>,
}

/// The unread mark before an entry or a message: a dot, named for assistive technology.
pub fn unread_mark(cx: &App) -> AnyElement {
    let label: SharedString = tr::activity::unread().into();
    div()
        .id("unread-mark")
        .role(Role::Image)
        .named_tip(label)
        .flex_none()
        .size(px(8.))
        .rounded_full()
        .bg(cx.tokens().accent)
        .into_any_element()
}

/// A "Go to message" link, which runs `on_go` and then goes to `destination`. Where it stands
/// alone, it is named by `said`, what it leads to, before its own words, as that is all a screen
/// reader says of what it stands beside as the reader moves from one to the next; in a row that
/// is itself a stop (`Listed::focus`), whose name says the message, it is named by its words.
pub fn go_link(
    id: SharedString,
    said: Option<String>,
    destination: Destination,
    on_go: Option<Run>,
    navigate: &Navigate,
    cx: &App,
) -> impl IntoElement + use<> {
    let navigate = navigate.clone();
    div()
        .id(id)
        .test_support()
        .role(Role::Link)
        .aria_label(joined(said.into_iter().chain([tr::pins::jump()])))
        .tab_index(0)
        .flex_none()
        .px_1()
        .rounded_sm()
        .text_xs()
        .text_color(cx.tokens().accent)
        .cursor_pointer()
        .hover(|link| link.underline())
        .on_click(move |_, window, cx| {
            if let Some(on_go) = &on_go {
                on_go(window, cx);
            }
            navigate(destination.clone(), window, cx)
        })
        .child(tr::pins::jump())
}

/// Draws `listed`.
pub fn row(
    listed: Listed,
    bodies: &Entity<Bodies>,
    sync: &Sync,
    io: &Io,
    navigate: &Navigate,
    cx: &App,
) -> AnyElement {
    let tokens = cx.tokens();
    let store = sync.store();
    let id = listed.id;
    let author = listed.message.map(|message| message.author);
    let name = author
        .and_then(|author| person_name(author, listed.community, &store))
        .unwrap_or_else(|| {
            if listed.message.is_some() {
                tr::unknown_user()
            } else {
                String::new()
            }
        });
    let icon = author
        .and_then(|author| store.user(author))
        .and_then(|user| user.icon);
    let blocked = author.is_some_and(|author| store.silenced(author));
    let coming = author.is_some_and(|author| on_the_way(author, &store));
    let picture = match listed.message {
        Some(_) if !coming => avatar(&name, icon, AvatarSize::Sm, sync, cx),
        _ => waiting::skeleton()
            .size(px(24.))
            .flex_none()
            .rounded_full()
            .into_any_element(),
    };
    let sent = listed
        .message
        .map(|message| i18n::date_time(io.local_time(message.timestamp.timestamp_millis())));
    let label = match listed.message {
        _ if blocked => tr::blocking::blocked_messages(1),
        Some(message) => joined(
            listed
                .unread
                .then(tr::activity::unread)
                .into_iter()
                .chain([bodies.read(cx).heard(message, listed.community, &store)])
                .chain(listed.place.clone()),
        ),
        None => tr::loading(),
    };
    let body = match listed.message {
        _ if blocked => hidden_message(cx).into_any_element(),
        Some(message) => bodies
            .read(cx)
            .body(message, listed.community, listed.column, &store, cx),
        None => waiting::loading(SharedString::from(format!("listed-loading-{id}")))
            .gap_1()
            .child(waiting::skeleton().h(px(14.)).w(relative(0.9)))
            .child(waiting::skeleton().h(px(14.)).w(relative(0.5)))
            .into_any_element(),
    };
    drop(store);
    let said = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .items_center()
        .gap_2()
        .min_w_0()
        .when(listed.unread, |said| said.child(unread_mark(cx)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .when_some(
                    author.and_then(|author| {
                        crate::manage::colors::name_color(sync, author, listed.community, cx)
                    }),
                    |name, color| name.text_color(color),
                )
                .child(match author {
                    Some(_) if coming => {
                        name_on_the_way(SharedString::from(format!("listed-author-loading-{id}")))
                    }
                    _ => name.clone().into_any_element(),
                }),
        )
        .children(sent.clone().map(|sent| {
            div()
                .flex_none()
                .text_xs()
                .text_color(tokens.ink_faint)
                .child(sent)
        }));
    let head = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .min_w_0()
        .child(said)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_none()
                .items_center()
                .gap_1()
                // Half of it widens each one's touch area, where a larger button would leave the
                // name no room.
                .when(crate::layout::touch_only(), |offered| offered.gap_5())
                .children(listed.go.clone().filter(|_| listed.message.is_some()).map(
                    |destination| {
                        go_link(
                            SharedString::from(format!("go-{id}")),
                            listed.focus.is_none().then(|| label.clone()),
                            destination,
                            listed.on_go.clone(),
                            navigate,
                            cx,
                        )
                    },
                ))
                .children(listed.actions.iter().map(RowAction::button)),
        );
    let frame = h_flex()
        .id(SharedString::from(format!("listed-{id}")))
        .test_support()
        .role(if listed.focus.is_some() {
            Role::Article
        } else {
            Role::ListItem
        })
        .aria_label(label)
        .when_some(listed.focus.clone(), |row, focus| stop_at(row, &focus, cx))
        // Outside such a list, a message with nothing to go by is a stop of the Tab key itself,
        // as the way to every other is: otherwise the keyboard would reach nothing that says it.
        .when(
            listed.focus.is_none() && listed.go.is_none() && listed.message.is_some(),
            |row| {
                row.tab_index(0)
                    .focus_visible(|row| row.bg(tokens.surface_hover))
            },
        )
        .flex_row_dir(cx)
        .items_start()
        .w_full()
        .gap_2()
        .px_2()
        .py_1p5()
        .rounded_md()
        .hover(|row| row.bg(tokens.surface_hover))
        // The author is said in the row's name.
        .child(
            div()
                .id(SharedString::from(format!("listed-picture-{id}")))
                .aria_hidden(true)
                .flex_none()
                .pt_0p5()
                .child(picture),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(head)
                .children(
                    listed
                        .place
                        .filter(|place| !place.is_empty())
                        .map(|place| div().text_xs().text_color(tokens.ink_muted).child(place)),
                )
                .child(body),
        );
    let stop = listed.focus.is_some();
    let in_list = move |row: AnyElement| match stop {
        true => item(SharedString::from(format!("listed-item-{id}")), row),
        false => row,
    };
    let Some(message) = listed.message else {
        return in_list(frame.into_any_element());
    };
    // Nothing to copy of what is hidden.
    let text: SharedString = if blocked {
        SharedString::default()
    } else {
        message.content.clone().into()
    };
    let link: SharedString = message_url(
        sync.client().base_url(),
        listed
            .community
            .map(|community| community.0.to_string())
            .as_deref(),
        &message.channel_id.0.to_string(),
        &id.0.to_string(),
    )
    .unwrap_or_default()
    .into();
    let (actions, go, on_go, navigate) =
        (listed.actions, listed.go, listed.on_go, navigate.clone());
    let frame = frame.named_context_menu(tr::message_actions_label(), move |menu, _, _| {
        let copy = |text: SharedString, copied: String| {
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                window.push_notification(Notification::new().message(copied.clone()), cx);
            }
        };
        let (on_go, navigate) = (on_go.clone(), navigate.clone());
        let menu = menu.when_some(go.clone(), move |menu, destination| {
            menu.item(
                PopupMenuItem::new(tr::pins::jump())
                    .icon(Icon::ArrowBendDownRight.along_text())
                    .on_click(move |_, window, cx| {
                        if let Some(on_go) = &on_go {
                            on_go(window, cx);
                        }
                        navigate(destination.clone(), window, cx)
                    }),
            )
        });
        actions
            .iter()
            .fold(menu, |menu, action| menu.item(action.item()))
            .when(!text.is_empty(), |menu| {
                menu.item(
                    PopupMenuItem::new(tr::copy_message_text())
                        .icon(Icon::Copy)
                        .on_click(copy(text.clone(), tr::copied_message_text())),
                )
            })
            .item(
                PopupMenuItem::new(tr::reports::copy_link())
                    .icon(Icon::Link)
                    .on_click(copy(link.clone(), tr::reports::copied_link())),
            )
    });
    in_list(frame.into_any_element())
}

/// What stands in for a listed message while it is read, sized like one, inside a
/// [`waiting::waiting`] region.
pub fn row_skeleton(at: usize) -> AnyElement {
    h_flex()
        .gap_2()
        .px_2()
        .py_1p5()
        .child(waiting::skeleton().size(px(24.)).flex_none().rounded_full())
        .child(
            v_flex()
                .flex_1()
                .gap_1p5()
                .child(
                    waiting::skeleton()
                        .h(px(14.))
                        .w(px(if at.is_multiple_of(2) { 96. } else { 64. })),
                )
                .child(waiting::skeleton().h(px(14.)).w(relative(0.8))),
        )
        .into_any_element()
}
