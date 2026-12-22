//! Threads (`ThreadPanel.tsx`, `FollowButton.tsx`, `ThreadSummary` in `MessageItem.tsx`): the
//! summary under a message that started one, and the panel beside the channel that shows a
//! thread. The panel is headed by the message the thread started from, drawn by the channel's
//! conversation as one of its rows, then the replies and the box that replies there; for a
//! thread not made yet, the box whose first reply makes it ([`Composer::new_thread`]). Once the
//! message names its thread, made by that reply or by someone else's meanwhile, the thread shows
//! in its place; a thread removed with the dropped first reply that made it gives way to the
//! message's thread not made yet again.

use crate::composer::Composer;
use crate::conversation::{Conversation, Head};
use crate::copy_id::{CopyIdButton, IdThing};
use crate::failure::say_failure;
use crate::icons::{Icon, Weight};
use crate::layout::IconButton as _;
use crate::listed::Asked;
use crate::navigate::Navigate;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_core::composer::drafts::Drafts;
use aspen_client_core::deployments::Deployments;
use aspen_client_core::i18n::tr;
use aspen_client_core::store::{Missing, RecordStore, Topic};
use aspen_client_core::sync::{Shown, Sync};
use aspen_client_core::threads::summary;
use aspen_client_io::Io;
use aspen_wire::{ChannelId, MessageId};
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon as KitIcon, Selectable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The summary under `thread`'s starter: how many replies it has, or View thread for none, and
/// when the last came; pressing it opens the thread.
pub fn summary_link(
    thread: ChannelId,
    store: &RecordStore,
    sync: &Sync,
    io: &Io,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let held = store.channel(thread);
    if held.is_none() && !store.missing(Missing::Channel(thread)) {
        sync.ensure_channel(thread);
    }
    let io = io.clone();
    let (label, last) = summary(held, |at| io.local_time(at));
    let tokens = cx.tokens();
    div()
        .id(SharedString::from(format!("thread-summary-{}", thread.0)))
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_x(px(6.))
        .mt_1()
        .px_1()
        .py_0p5()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(tokens.accent)
        .hover(|style| style.bg(tokens.surface_hover))
        .test_support()
        .role(Role::Link)
        .aria_label(match &last {
            Some(last) => format!("{label} · {last}"),
            None => label.clone(),
        })
        .tab_index(0)
        .on_click(move |_, window, cx| on_open(window, cx))
        .child(KitIcon::new(Icon::ChatsCircle).size(px(16.)))
        .child(div().whitespace_nowrap().child(label))
        .children(last.map(|last| {
            div()
                .font_weight(FontWeight::NORMAL)
                .text_color(tokens.ink_faint)
                .child(format!("· {last}"))
        }))
        .into_any_element()
}

/// "View thread" under an echo, opening the thread `thread` its reply is in, once the thread's
/// starter is known.
pub fn view_thread_link(
    thread: ChannelId,
    store: &RecordStore,
    sync: &Sync,
    on_open: impl Fn(MessageId, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let held = store.channel(thread);
    if held.is_none() && !store.missing(Missing::Channel(thread)) {
        sync.ensure_channel(thread);
    }
    let starter = held?.starter_message?;
    let tokens = cx.tokens();
    Some(
        div()
            .id(SharedString::from(format!("echo-thread-{}", thread.0)))
            .w_auto()
            .cursor_pointer()
            .text_xs()
            .text_color(tokens.accent)
            .hover(|style| style.underline())
            .test_support()
            .role(Role::Link)
            .aria_label(tr::threads::view_thread())
            .tab_index(0)
            .on_click(move |_, window, cx| on_open(starter, window, cx))
            .child(tr::threads::view_thread())
            .into_any_element(),
    )
}

/// Asks the view holding the panel to close it.
pub struct CloseThread;

/// What the panel shows beneath its starter.
enum Body {
    Thread {
        thread: ChannelId,
        conversation: Entity<Conversation>,
        _remeasured: Option<Subscription>,
    },
    /// The message names no thread yet: the box whose first reply makes it.
    New { composer: Entity<Composer> },
}

pub struct ThreadPanel {
    sync: Sync,
    io: Io,
    drafts: Drafts,
    /// The account's other deployments, which the box's bot commands pick deployments from.
    deployments: Deployments<Sync>,
    navigate: Navigate,
    /// The channel's conversation, which draws the starter.
    parent: WeakEntity<Conversation>,
    parent_channel: ChannelId,
    starter: MessageId,
    body: Body,
    following: Option<Task<()>>,
    asked: Asked,
    /// Keeps the starter, drawn at the panel's head, while the panel is open.
    _starter: Shown,
}

impl ThreadPanel {
    /// The panel of the thread `starter`, a message of `parent_channel` shown by `parent`,
    /// starts: the thread it names, or the box that makes one.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sync: Sync,
        io: Io,
        drafts: Drafts,
        deployments: Deployments<Sync>,
        navigate: Navigate,
        parent: &Entity<Conversation>,
        parent_channel: ChannelId,
        starter: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let thread = sync
            .store()
            .message(starter)
            .and_then(|message| message.thread);
        let parent = parent.downgrade();
        let body = Self::body(
            &sync,
            &io,
            &drafts,
            &deployments,
            &navigate,
            &parent,
            parent_channel,
            starter,
            thread,
            window,
            cx,
        );
        let shown_starter = sync.show(Topic::Message(starter));
        ThreadPanel {
            sync,
            io,
            drafts,
            deployments,
            navigate,
            parent,
            parent_channel,
            starter,
            body,
            following: None,
            asked: Asked::default(),
            _starter: shown_starter,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn body(
        sync: &Sync,
        io: &Io,
        drafts: &Drafts,
        deployments: &Deployments<Sync>,
        navigate: &Navigate,
        parent: &WeakEntity<Conversation>,
        parent_channel: ChannelId,
        starter: MessageId,
        thread: Option<ChannelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Body {
        let head = starter_head(sync, parent, starter, cx);
        let (sync, io, drafts, deployments) = (
            sync.clone(),
            io.clone(),
            drafts.clone(),
            deployments.clone(),
        );
        match thread {
            Some(thread) => {
                sync.ensure_channel(thread);
                let navigate = navigate.clone();
                let conversation = cx.new(|cx| {
                    let mut conversation = Conversation::thread(
                        sync,
                        io,
                        drafts,
                        deployments,
                        navigate,
                        thread,
                        window,
                        cx,
                    );
                    conversation.set_head(starter, head, cx);
                    conversation
                });
                // What the channel's conversation shows of the starter (a spoiler revealed, a
                // file opened) changes its height in this list.
                let remeasured = parent.upgrade().map(|parent| {
                    let conversation = conversation.downgrade();
                    cx.observe(&parent, move |_, _, cx| {
                        if let Some(conversation) = conversation.upgrade() {
                            conversation.read(cx).remeasure_head();
                        }
                    })
                });
                Body::Thread {
                    thread,
                    conversation,
                    _remeasured: remeasured,
                }
            }
            None => Body::New {
                composer: cx.new(|cx| {
                    Composer::new_thread(
                        sync,
                        io,
                        drafts,
                        deployments,
                        parent_channel,
                        starter,
                        window,
                        cx,
                    )
                }),
            },
        }
    }

    /// The message whose thread the panel shows.
    pub fn starter(&self) -> MessageId {
        self.starter
    }

    /// The thread shown, once the starter names one.
    pub fn thread(&self) -> Option<ChannelId> {
        match &self.body {
            Body::Thread { thread, .. } => Some(*thread),
            Body::New { .. } => None,
        }
    }

    /// The thread's conversation, once the starter names a thread.
    pub fn conversation(&self) -> Option<&Entity<Conversation>> {
        match &self.body {
            Body::Thread { conversation, .. } => Some(conversation),
            Body::New { .. } => None,
        }
    }

    /// Follows what the store changed: the thread made, or removed with the first reply that
    /// made it, and what its conversation or box shows.
    pub fn changed(&mut self, topics: &[Topic], window: &mut Window, cx: &mut Context<Self>) {
        let named = self
            .sync
            .store()
            .message(self.starter)
            .and_then(|message| message.thread);
        let shown = match &self.body {
            Body::Thread { thread, .. } => Some(*thread),
            Body::New { .. } => None,
        };
        // The thread shown goes when the message names another, or names none and the thread
        // was removed with the first reply that made it.
        let removed = shown.is_some_and(|thread| {
            let store = self.sync.store();
            store.channel(thread).is_none() && store.missing(Missing::Channel(thread))
        });
        if named != shown && (named.is_some() || removed) {
            self.body = Self::body(
                &self.sync,
                &self.io,
                &self.drafts,
                &self.deployments,
                &self.navigate,
                &self.parent,
                self.parent_channel,
                self.starter,
                named,
                window,
                cx,
            );
        } else {
            match &self.body {
                Body::Thread { conversation, .. } => {
                    conversation.update(cx, |conversation, cx| conversation.changed(topics, cx))
                }
                Body::New { composer } => {
                    composer.update(cx, |composer, cx| composer.changed(topics, cx))
                }
            }
        }
        cx.notify();
    }

    fn set_following(
        &mut self,
        thread: ChannelId,
        following: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sync = self.sync.clone();
        self.following = Some(cx.spawn_in(window, async move |panel, cx| {
            let set = sync.set_following(thread, following).await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                panel.following = None;
                if let Err(error) = set {
                    say_failure(&panel.sync, &error, window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The panel's head: its name, the thread's bell once it is made, and closing it.
    fn header(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let thread = match &self.body {
            Body::Thread { thread, .. } => Some(*thread),
            Body::New { .. } => None,
        };
        let following = thread.map(|thread| self.sync.store().follows(thread));
        div()
            .flex_row_dir(cx)
            .flex_none()
            .min_h(window.rem_size() * 3.25 + px(1.))
            .items_center()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(tokens.line)
            .child(
                KitIcon::new(Icon::ChatsCircle)
                    .size(px(18.))
                    .text_color(tokens.ink_faint),
            )
            .child(
                spoken::heading(
                    "thread-heading",
                    crate::layout::pane_heading_level(window),
                    tr::threads::heading(),
                )
                .flex_1()
                .font_weight(FontWeight::SEMIBOLD),
            )
            .children(thread.zip(following).map(|(thread, following)| {
                let label = if following {
                    tr::threads::unfollow()
                } else {
                    tr::threads::follow()
                };
                Button::new("thread-follow")
                    .ghost()
                    .in_a_bar(
                        match following {
                            true => Icon::BellRinging.weight(Weight::Fill),
                            false => Icon::BellSimple.weight(Weight::Regular),
                        },
                        18.,
                        4.,
                    )
                    .selected(following)
                    .loading(self.following.is_some())
                    .tooltip(label)
                    .accessibility_description(tr::threads::follow_hint())
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        panel.set_following(thread, !following, window, cx)
                    }))
            }))
            .child(
                Button::new("thread-close")
                    .ghost()
                    .in_a_bar(Icon::X, 18., 4.)
                    .accessibility_label(tr::threads::close())
                    .tooltip(tr::threads::close())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CloseThread))),
            )
            .children(
                thread
                    .filter(|_| crate::copy_id::on(&self.sync))
                    .map(|thread| CopyIdButton::new("thread-id", thread.0, IdThing::Thread)),
            )
            .into_any_element()
    }
}

impl EventEmitter<CloseThread> for ThreadPanel {}

impl Render for ThreadPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let header = self.header(window, cx);
        let ask = {
            let store = self.sync.store();
            store.message(self.starter).is_none() && self.asked.first(self.starter, &store)
        };
        if ask {
            let sync = self.sync.clone();
            let starter = self.starter;
            cx.spawn(async move |_, _| {
                if let Err(error) = sync.load_message(starter).await {
                    log::warn!("reading a thread's starter failed: {error}");
                }
            })
            .detach();
        }
        let body = match &self.body {
            Body::Thread { conversation, .. } => conversation.clone().into_any_element(),
            Body::New { composer } => v_flex()
                .flex_1()
                .min_h_0()
                .child({
                    let head = starter_head(&self.sync, &self.parent, self.starter, cx);
                    div().flex_none().max_h(px(240.)).child((head.draw)(cx))
                })
                .child(
                    div()
                        .flex_1()
                        .px_4()
                        .py_3()
                        .text_sm()
                        .text_color(tokens.ink_faint)
                        .child(tr::threads::first_reply()),
                )
                .child(composer.clone())
                .into_any_element(),
        };
        // The landmark is the pane the panel is drawn in (`home`), which holds its edge too.
        v_flex()
            .id("thread-panel")
            .size_full()
            .bg(tokens.surface)
            .border_s(px(1.), cx)
            .border_color(tokens.line)
            .child(header)
            .child(body)
    }
}

/// The head of the thread of `starter`: the starter as `parent`, its channel's conversation,
/// draws it, or a note that it was deleted.
fn starter_head(
    sync: &Sync,
    parent: &WeakEntity<Conversation>,
    starter: MessageId,
    cx: &App,
) -> Head {
    let (sync, parent) = (sync.clone(), parent.clone());
    let focus = parent
        .upgrade()
        .map(|parent| parent.read(cx).starter_focus().clone());
    let draw = Rc::new(move |cx: &App| {
        let tokens = cx.tokens();
        let row = parent
            .upgrade()
            .and_then(|parent| parent.read(cx).starter_row(starter, cx));
        let gone = sync.store().missing(Missing::Message(starter));
        div()
            .relative()
            .w_full()
            .pb_2()
            // The rule under it keeps the list's sides clear, as its rows do.
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(rems(1.))
                    .right(rems(1.))
                    .h(px(1.))
                    .bg(tokens.line),
            )
            .children(row)
            .when(gone, |head| {
                head.child(
                    div()
                        .px_4()
                        .text_sm()
                        .italic()
                        .text_color(tokens.ink_faint)
                        .child(tr::threads::starter_deleted()),
                )
            })
            .into_any_element()
    });
    Head { draw, focus }
}
