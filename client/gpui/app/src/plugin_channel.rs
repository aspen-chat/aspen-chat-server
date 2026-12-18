//! A channel of a plugin's kind: the plugin's view of it, in a [`BrowserView`], and the app's side
//! of its bridge (`spec/plugins.md`, Views), or word that it needs a plugin that does not run here
//! when no plugin the deployment runs declares its kind. The TypeScript client's
//! `PluginChannel.tsx`.
//!
//! What the bridge answers and when is `aspen_client_core::plugin_view`'s; this drives it with
//! [`BrowserView`]'s own interface alone ([`EmbedEvent`], [`BrowserView::reply`],
//! [`BrowserView::post`], [`BrowserView::set_context`]), so it is the same whatever hosts the
//! page.

use crate::embed::{BrowserView, EmbedEvent, Face, Page, notice};
use crate::fonts::{self, FontRole};
use crate::theme::{Look, Scheme};
use aspen_client_core::i18n::tr;
use aspen_client_core::plugin_view::{self, Answer, Asked, ChosenFonts, THEME_TOKENS, Theme};
use aspen_client_core::store::Topic;
use aspen_client_core::sync::{PluginEvent, PluginEventSubscription, Sync};
use aspen_wire::{ChannelId, CommunityId, MessageId};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::rc::Rc;

/// What a plugin's view asks of whatever shows the channel.
#[derive(Debug, Clone, PartialEq)]
pub enum PluginChannelEvent {
    /// The page asked to open `channel` (in `community`, `None` for a DM), at `message` when it
    /// names one; the channel is one the person holds.
    Open {
        channel: ChannelId,
        community: Option<CommunityId>,
        message: Option<MessageId>,
    },
}

/// Shows the channel `channel`, of a plugin's kind, on `sync`'s deployment. The home calls this
/// for a channel whose `ty` is `plugin`, renders what it answers beneath the channel's header,
/// calls [`PluginChannel::changed`] with what the sync says changed, and acts on its
/// [`PluginChannelEvent`]s.
pub fn plugin_channel(sync: Sync, channel: ChannelId, cx: &mut App) -> Entity<PluginChannel> {
    cx.new(|cx| PluginChannel::new(sync, channel, cx))
}

pub struct PluginChannel {
    sync: Sync,
    channel: ChannelId,
    /// The plugin's view, while a plugin the deployment runs declares the channel's kind.
    shown: Option<Shown>,
    /// The person's own faces drawn now, as last read for the page.
    faces: Vec<Face>,
    /// The families `faces` are of, or are being read for.
    chosen: ChosenFonts,
    reading_faces: Option<Task<()>>,
    _look: [Subscription; 2],
}

/// A plugin's view of the channel, as one page: another plugin, or another page of it, is
/// another view.
struct Shown {
    plugin: String,
    src: String,
    community: Option<CommunityId>,
    browser: Entity<BrowserView>,
    /// What `hello` says, as the page was last told.
    context: serde_json::Value,
    theme: Theme,
    _asked: Subscription,
    _events: PluginEventSubscription,
    _heard: Task<()>,
}

impl EventEmitter<PluginChannelEvent> for PluginChannel {}

impl PluginChannel {
    fn new(sync: Sync, channel: ChannelId, cx: &mut Context<Self>) -> PluginChannel {
        let look = cx.observe_global::<Look>(|this, cx| this.settle(cx));
        let this = cx.entity().downgrade();
        let chosen = fonts::observe_chosen(cx, move |cx| {
            let _ = this.update(cx, |this, cx| this.settle(cx));
        });
        let mut this = PluginChannel {
            sync,
            channel,
            shown: None,
            faces: Vec::new(),
            chosen: ChosenFonts::default(),
            reading_faces: None,
            _look: [look, chosen],
        };
        this.settle(cx);
        this
    }

    pub fn channel(&self) -> ChannelId {
        self.channel
    }

    /// The store changed: the plugins the deployment runs, the channel, or the person may be
    /// what the view shows or tells its page.
    pub fn changed(&mut self, topics: &[Topic], cx: &mut Context<Self>) {
        let ours = topics.iter().any(|topic| match topic {
            Topic::Plugins | Topic::Me => true,
            Topic::Channel(channel) => *channel == self.channel,
            _ => false,
        });
        if ours {
            self.settle(cx);
        }
    }

    /// Shows the view of the plugin that declares the channel's kind, a new one when that is
    /// another page, and tells the page what changed of its context and theme.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let api_base = self.sync.client().base_url().to_owned();
        let chosen = chosen_fonts(cx);
        let theme = bridge_theme(cx, &chosen, &api_base);
        if self.chosen != chosen {
            self.chosen = chosen;
            let reading = fonts::chosen_faces(cx);
            self.reading_faces = Some(cx.spawn(async move |this, cx| {
                let faces = reading.await;
                let _ = this.update(cx, |this, cx| this.read_faces(faces, cx));
            }));
        }
        let found = {
            let store = self.sync.store();
            store.channel(self.channel).and_then(|channel| {
                let (plugin, kind) = store.plugin_kind(channel.plugin_type.as_deref()?)?;
                let context =
                    plugin_view::context(plugin, kind, channel, store.me(), &api_base, &theme);
                Some((
                    plugin.id.clone(),
                    format!("{api_base}{}", kind.view),
                    channel.community,
                    tr::plugins::view_title(&channel.name, &plugin.name),
                    tr::plugins::view_left(&plugin.name),
                    context,
                ))
            })
        };
        let Some((plugin, src, community, title, left, context)) = found else {
            if self.shown.take().is_some() {
                cx.notify();
            }
            return;
        };
        match &mut self.shown {
            Some(shown) if shown.plugin == plugin && shown.src == src => {
                if shown.theme != theme {
                    shown
                        .browser
                        .read(cx)
                        .post(&plugin_view::theme_message(&theme));
                    shown.theme = theme;
                }
                if shown.context != context {
                    shown
                        .browser
                        .update(cx, |browser, _| browser.set_context(context.clone()));
                    shown.context = context;
                }
                shown.community = community;
            }
            _ => {
                let page = Page::PluginView {
                    src: src.clone(),
                    title,
                };
                let browser = cx.new(|cx| {
                    BrowserView::new(page, None, Some(left.into()), Some(context.clone()), cx)
                });
                let faces = self.faces.clone();
                browser.update(cx, |browser, _| browser.set_faces(faces));
                let asked = cx.subscribe(&browser, Self::asked);
                let (sender, mut heard) = mpsc::unbounded::<PluginEvent>();
                // The sync tells its listeners while it applies an event, when no view may be
                // updated, so each event waits for the window's turn.
                let events = self.sync.on_plugin_event(Rc::new(move |event| {
                    let _ = sender.unbounded_send(event.clone());
                }));
                let heard = cx.spawn(async move |this, cx| {
                    while let Some(event) = heard.next().await {
                        if this.update(cx, |this, cx| this.heard(&event, cx)).is_err() {
                            break;
                        }
                    }
                });
                self.shown = Some(Shown {
                    plugin,
                    src,
                    community,
                    browser,
                    context,
                    theme,
                    _asked: asked,
                    _events: events,
                    _heard: heard,
                });
                cx.notify();
            }
        }
    }

    /// Hands the page the faces its theme's stacks already name.
    fn read_faces(&mut self, faces: Vec<Face>, cx: &mut Context<Self>) {
        self.faces.clone_from(&faces);
        if let Some(shown) = &self.shown {
            let told = plugin_view::theme_message(&shown.theme);
            shown.browser.update(cx, |browser, _| {
                browser.set_faces(faces);
                browser.post(&told);
            });
        }
    }

    /// Tells the page the plugin's events for the channel, its community, and the person.
    fn heard(&mut self, event: &PluginEvent, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            return;
        };
        if let Some(message) =
            plugin_view::event_message(event, &shown.plugin, self.channel, shown.community)
        {
            shown.browser.read(cx).post(&message);
        }
    }

    /// Answers what the page asked, over the port it asked on.
    fn asked(&mut self, browser: Entity<BrowserView>, event: &EmbedEvent, cx: &mut Context<Self>) {
        let (port, message) = match event {
            EmbedEvent::Message { port, message } => (*port, message),
            // The view offers to load the page again, which then has a port of its own.
            EmbedEvent::Left => return,
        };
        let (Some(asked), Some(shown)) = (Asked::read(message), &self.shown) else {
            return;
        };
        let answering = plugin_view::answer(self.sync.clone(), shown.plugin.clone(), asked);
        let browser = browser.downgrade();
        cx.spawn(async move |this, cx| {
            let answer = answering.await;
            let _ = this.update(cx, |_, cx| match answer {
                Answer::Reply(message) => {
                    if let Some(browser) = browser.upgrade() {
                        browser.read(cx).reply(port, &message);
                    }
                }
                Answer::Open {
                    channel,
                    community,
                    message,
                } => cx.emit(PluginChannelEvent::Open {
                    channel,
                    community,
                    message,
                }),
                Answer::Nothing => {}
            });
        })
        .detach();
    }
}

/// The families the person draws in now.
fn chosen_fonts(cx: &App) -> ChosenFonts {
    let chosen = |role| fonts::chosen(role, cx).map(String::from);
    ChosenFonts {
        text: chosen(FontRole::Text),
        code: chosen(FontRole::Code),
    }
}

/// The theme drawn now, as a view of the deployment at `api_base` is handed it.
fn bridge_theme(cx: &App, chosen: &ChosenFonts, api_base: &str) -> Theme {
    let look = cx.global::<Look>();
    let tokens = look.tokens();
    let colors: BTreeMap<&'static str, String> = THEME_TOKENS
        .into_iter()
        .filter_map(|token| {
            let color = tokens.named(token);
            if color.is_none() {
                log::error!("the theme has no --color-{token} for plugins' views");
            }
            color.map(|color| {
                (
                    token,
                    plugin_view::css_color(color.r, color.g, color.b, color.a),
                )
            })
        })
        .collect();
    let scheme = match look.scheme {
        Scheme::Light => plugin_view::Scheme::Light,
        Scheme::Dark => plugin_view::Scheme::Dark,
    };
    Theme::new(colors, scheme, chosen, &fonts::view_fallbacks(), api_base)
}

impl Render for PluginChannel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.shown {
            Some(shown) => div()
                .size_full()
                .child(shown.browser.clone())
                .into_any_element(),
            None => notice(tr::plugins::needs_plugin(), None, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::theme::{Contrast, Palette, Scheme};
    use aspen_client_core::plugin_view::THEME_TOKENS;

    /// A view is handed every token it is promised, in every palette.
    #[test]
    fn every_palette_has_every_token_a_view_is_handed() {
        for palette in Palette::ALL {
            for scheme in [Scheme::Light, Scheme::Dark] {
                for contrast in [Contrast::Standard, Contrast::More] {
                    let tokens = palette.tokens(scheme, contrast);
                    for token in THEME_TOKENS {
                        assert!(tokens.named(token).is_some(), "{}: {token}", palette.name());
                    }
                }
            }
        }
    }
}
