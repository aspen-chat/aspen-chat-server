//! The registered voice servers (`VoiceServers.tsx`), for holders of Manage voice servers:
//! adding one, changing its name, address, capacity, and whether new calls may start on it, and
//! removing it, which ends any call on it. Each shows what the voice server must be given to
//! report as itself: its id, for its `voice_server.toml`, and its NATS user's entry. How each is
//! doing is under the fleet's health, beside it.

use super::parts::{
    Read, choice_checkbox, field, input_of, read_failed, section, typed, typed_count,
};
use crate::failure::failure_text;
use crate::fonts::CodeFont;
use crate::manage::{Send, failed, open_confirm_then};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::VoiceServer;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::VoiceServerId;
use aspen_wire::message_enum::request::{VoiceServerCreateRequest, VoiceServerUpdateRequest};
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "admin-voice-servers";

/// The most participants a voice server may be given, as the server's `i32`.
const MAX_CAPACITY: i64 = i32::MAX as i64;

/// A new voice server's capacity until another is typed.
const DEFAULT_CAPACITY: i32 = 100;

/// How long a copy button says it copied.
const COPIED: Duration = Duration::from_millis(1500);

/// A voice server's name, address, and capacity as typed.
struct Draft {
    name: Entity<InputState>,
    url: Entity<InputState>,
    capacity: Entity<InputState>,
    pending: bool,
    error: Option<String>,
}

impl Draft {
    fn new(
        name: &str,
        url: &str,
        capacity: i32,
        window: &mut Window,
        cx: &mut Context<VoiceServers>,
    ) -> Draft {
        Draft {
            name: input_of(name.to_owned(), window, cx),
            url: input_of(url.to_owned(), window, cx),
            capacity: input_of(capacity.to_string(), window, cx),
            pending: false,
            error: None,
        }
    }

    /// What was typed, once every field holds something it may.
    fn values(&self, cx: &App) -> Option<(String, String, i32)> {
        let name = typed(&self.name, cx);
        let url = typed(&self.url, cx);
        let capacity = typed_count(&self.capacity, 1, MAX_CAPACITY, cx)?;
        (!name.is_empty() && !url.is_empty()).then_some((name, url, i32::try_from(capacity).ok()?))
    }

    fn draw(
        &self,
        id: &str,
        submit: String,
        on_submit: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let v = |hint: String| Some(hint);
        v_flex()
            .id(SharedString::from(format!("{id}-form")))
            .role(Role::Form)
            .gap_3()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.tokens().line)
            .child(field(
                SharedString::from(format!("{id}-name")),
                tr::admin::voice_server_admin::name(),
                v(tr::admin::voice_server_admin::name_hint()),
                &self.name,
                cx,
            ))
            .child(field(
                SharedString::from(format!("{id}-url")),
                tr::admin::voice_server_admin::url(),
                v(tr::admin::voice_server_admin::url_hint()),
                &self.url,
                cx,
            ))
            .child(field(
                SharedString::from(format!("{id}-capacity")),
                tr::admin::voice_server_admin::capacity_label(),
                v(tr::admin::voice_server_admin::capacity_hint()),
                &self.capacity,
                cx,
            ))
            .children(failed(
                SharedString::from(format!("{id}-failed")),
                self.error.clone(),
                cx,
            ))
            .child(
                h_flex().child(
                    Button::new(SharedString::from(format!("{id}-submit")))
                        .primary()
                        .small()
                        .label(submit)
                        .disabled(self.pending || self.values(cx).is_none())
                        .on_click(move |_, window, cx| on_submit(window, cx)),
                ),
            )
            .into_any_element()
    }
}

/// What a row shows besides the server itself.
#[derive(Default)]
struct Shown {
    setup: bool,
    /// The form changing it, while open.
    editing: Option<Draft>,
    error: Option<String>,
}

pub struct VoiceServers {
    sync: Sync,
    read: Read<Vec<VoiceServer>>,
    rows: Vec<(VoiceServerId, Shown)>,
    /// The form adding one, while open.
    adding: Option<Draft>,
    /// What was copied a moment ago, which its button says.
    copied: Option<(String, Task<()>)>,
}

fn read_of(view: &mut VoiceServers) -> &mut Read<Vec<VoiceServer>> {
    &mut view.read
}

impl VoiceServers {
    pub fn new(sync: Sync, cx: &mut Context<Self>) -> Self {
        let mut view = VoiceServers {
            sync,
            read: Read::default(),
            rows: Vec::new(),
            adding: None,
            copied: None,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = {
            let sync = sync.clone();
            async move { sync.voice_servers().await }
        };
        self.read.start(cx, &sync, read_of, load);
    }

    fn shown(&mut self, server: VoiceServerId) -> &mut Shown {
        if let Some(at) = self.rows.iter().position(|(id, _)| *id == server) {
            return &mut self.rows[at].1;
        }
        self.rows.push((server, Shown::default()));
        &mut self.rows.last_mut().expect("just pushed").1
    }

    fn set_enabled(&mut self, server: VoiceServerId, enabled: bool, cx: &mut Context<Self>) {
        self.shown(server).error = None;
        let sync = self.sync.clone();
        let request = VoiceServerUpdateRequest {
            enabled: Some(enabled),
            ..Default::default()
        };
        cx.spawn(async move |view, cx| {
            let done = sync.update_voice_server(server, &request).await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(_) => view.reload(cx),
                    Err(error) => {
                        let said = failure_text(&error, view.sync.client().base_url());
                        view.shown(server).error = Some(said);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, server: VoiceServerId, cx: &mut Context<Self>) {
        let Some(draft) = self.shown(server).editing.as_mut() else {
            return;
        };
        let Some((name, url, capacity)) = draft.values(cx) else {
            return;
        };
        draft.pending = true;
        draft.error = None;
        let request = VoiceServerUpdateRequest {
            name: Some(name),
            url: Some(url),
            capacity: Some(capacity),
            ..Default::default()
        };
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.update_voice_server(server, &request).await;
            let _ = view.update(cx, |view, cx| {
                let base = view.sync.client().base_url().to_owned();
                let shown = view.shown(server);
                match done {
                    Ok(_) => {
                        shown.editing = None;
                        view.reload(cx);
                    }
                    Err(error) => {
                        if let Some(draft) = shown.editing.as_mut() {
                            draft.pending = false;
                            draft.error = Some(failure_text(&error, &base));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.adding.as_mut() else {
            return;
        };
        let Some((name, url, capacity)) = draft.values(cx) else {
            return;
        };
        draft.pending = true;
        draft.error = None;
        let request = VoiceServerCreateRequest {
            name,
            url,
            capacity,
        };
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.create_voice_server(&request).await;
            let _ = view.update(cx, |view, cx| {
                match done {
                    Ok(server) => {
                        view.adding = None;
                        // The server just added shows how to set it up at once.
                        view.shown(server.id).setup = true;
                        view.reload(cx);
                    }
                    Err(error) => {
                        let said = failure_text(&error, view.sync.client().base_url());
                        if let Some(draft) = view.adding.as_mut() {
                            draft.pending = false;
                            draft.error = Some(said);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let reset = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = view.update(cx, |view, cx| {
                view.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((text, reset));
        cx.notify();
    }

    /// One thing the voice server must be given, with a way to copy it.
    fn copyable(
        &self,
        id: String,
        label: String,
        hint: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let copied = self.copied.as_ref().is_some_and(|(held, _)| *held == text);
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.clone()),
            )
            .child(div().text_xs().text_color(tokens.ink_muted).child(hint))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-text")))
                    .test_support()
                    .role(Role::Label)
                    .aria_label(text.clone())
                    .p_2()
                    .rounded_sm()
                    .border_1()
                    .border_color(tokens.line)
                    .bg(tokens.surface)
                    .code_font(cx)
                    .text_xs()
                    .child(text.clone()),
            )
            .child(
                h_flex().child(
                    Button::new(SharedString::from(id))
                        .outline()
                        .small()
                        .label(if copied {
                            tr::copied()
                        } else {
                            tr::admin::voice_server_admin::copy()
                        })
                        .accessibility_description(label)
                        .on_click(cx.listener(move |view, _, _, cx| view.copy(text.clone(), cx))),
                ),
            )
            .into_any_element()
    }

    fn row(&mut self, server: &VoiceServer, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let id = server.id;
        let key = id.to_string();
        let (setup, editing, error) = {
            let shown = self.shown(id);
            (shown.setup, shown.editing.is_some(), shown.error.clone())
        };
        let capacity = tr::admin::voice_server_admin::capacity(server.capacity);
        let details = if server.enabled {
            capacity
        } else {
            format!("{capacity} · {}", tr::admin::voice_server_admin::disabled())
        };
        let remove = {
            let sync = self.sync.clone();
            let view = cx.entity().downgrade();
            let name = server.name.clone();
            Button::new(SharedString::from(format!("voice-remove-{key}")))
                .outline()
                .small()
                .danger()
                .label(tr::admin::voice_server_admin::remove())
                .on_click(move |_, window, cx| {
                    let work: Send<()> = Rc::new(move |sync: Sync, ()| {
                        async move { sync.delete_voice_server(id).await }.boxed_local()
                    });
                    let view = view.clone();
                    open_confirm_then(
                        &sync,
                        tr::admin::voice_server_admin::remove_heading(&name).into(),
                        tr::admin::voice_server_admin::remove_explanation().into(),
                        tr::admin::voice_server_admin::remove().into(),
                        None,
                        work,
                        Rc::new(move |_, cx| {
                            let _ = view.update(cx, |view, cx| view.reload(cx));
                        }),
                        window,
                        cx,
                    );
                })
        };
        let form = editing.then(|| {
            let view = cx.entity().downgrade();
            let draft = self.shown(id).editing.as_ref().expect("editing");
            draft.draw(
                &format!("voice-edit-{key}"),
                tr::admin::voice_server_admin::save(),
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.save(id, cx));
                },
                cx,
            )
        });
        let setup_panel = setup.then(|| {
            v_flex()
                .gap_3()
                .p_3()
                .rounded_md()
                .bg(tokens.surface_sunken)
                .child(self.copyable(
                    format!("voice-id-{key}"),
                    tr::admin::voice_server_admin::id_label(),
                    tr::admin::voice_server_admin::id_hint(),
                    format!("id = \"{}\"", id.0),
                    cx,
                ))
                .child(self.copyable(
                    format!("voice-nats-{key}"),
                    tr::admin::voice_server_admin::nats_label(),
                    tr::admin::voice_server_admin::nats_hint(),
                    server.nats_user.clone(),
                    cx,
                ))
        });
        let enabled = server.enabled;
        let checkbox = {
            let view = cx.entity().downgrade();
            choice_checkbox(
                SharedString::from(format!("voice-enabled-{key}")),
                tr::admin::voice_server_admin::enabled(),
                Some(tr::admin::voice_server_admin::enabled_hint()),
                enabled,
                false,
                move |checked, _, cx| {
                    let _ = view.update(cx, |view, cx| view.set_enabled(id, checked, cx));
                },
                cx,
            )
        };
        let (name, url) = (server.name.clone(), server.url.clone());
        let editing_server = (server.name.clone(), server.url.clone(), server.capacity);
        v_flex()
            .id(SharedString::from(format!("voice-server-{key}")))
            .role(Role::ListItem)
            .aria_label(name.clone())
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(tokens.line)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.))
                            .child(div().font_weight(FontWeight::MEDIUM).child(name))
                            .child(div().text_xs().text_color(tokens.ink_muted).child(url))
                            .child(
                                crate::spoken::said(
                                    SharedString::from(format!("voice-details-{key}")),
                                    details,
                                )
                                .text_xs()
                                .text_color(tokens.ink_muted)
                                .test_support(),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("voice-setup-{key}")))
                            .outline()
                            .small()
                            .label(tr::admin::voice_server_admin::setup())
                            .aria_expanded(setup)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let shown = view.shown(id);
                                shown.setup = !shown.setup;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("voice-edit-{key}")))
                            .outline()
                            .small()
                            .label(tr::admin::voice_server_admin::edit())
                            .aria_expanded(editing)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let (name, url, capacity) = editing_server.clone();
                                let open = view.shown(id).editing.is_some();
                                let draft =
                                    (!open).then(|| Draft::new(&name, &url, capacity, window, cx));
                                view.shown(id).editing = draft;
                                cx.notify();
                            })),
                    )
                    .child(remove),
            )
            .child(checkbox)
            .children(failed(
                SharedString::from(format!("voice-failed-{key}")),
                error,
                cx,
            ))
            .children(setup_panel)
            .children(form)
            .into_any_element()
    }
}

impl Render for VoiceServers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self.read.error.clone().map(|error| {
            let view = cx.entity().downgrade();
            read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            )
        });
        let servers = self.read.data.clone();
        let list = match servers {
            None if self.read.error.is_none() => Some(
                waiting::loading("admin-voice-servers-loading")
                    .gap_2()
                    .child(waiting::skeleton().h(px(56.)).w_full())
                    .child(waiting::skeleton().h(px(56.)).w_full())
                    .into_any_element(),
            ),
            None => None,
            Some(servers) if servers.is_empty() => Some(super::parts::note(
                "admin-voice-servers-none",
                tr::admin::no_voice_servers(),
                cx,
            )),
            Some(servers) => Some(
                v_flex()
                    .id("admin-voice-servers-list")
                    .role(Role::List)
                    .aria_label(tr::admin::voice_servers())
                    .rounded_md()
                    .border_1()
                    .border_color(cx.tokens().line)
                    .children(
                        servers
                            .iter()
                            .map(|server| self.row(server, cx))
                            .collect::<Vec<_>>(),
                    )
                    .into_any_element(),
            ),
        };
        let add = match &self.adding {
            Some(draft) => {
                let view = cx.entity().downgrade();
                draft.draw(
                    "voice-add",
                    tr::admin::voice_server_admin::add(),
                    move |_, cx| {
                        let _ = view.update(cx, |view, cx| view.add(cx));
                    },
                    cx,
                )
            }
            None => h_flex()
                .child(
                    Button::new("voice-add-open")
                        .outline()
                        .small()
                        .label(tr::admin::voice_server_admin::add())
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.adding = Some(Draft::new("", "", DEFAULT_CAPACITY, window, cx));
                            cx.notify();
                        })),
                )
                .into_any_element(),
        };
        section(
            ID,
            tr::admin::voice_servers(),
            Some(tr::admin::voice_server_admin::hint()),
            cx,
        )
        .children(failure)
        .children(list)
        .child(add)
    }
}
