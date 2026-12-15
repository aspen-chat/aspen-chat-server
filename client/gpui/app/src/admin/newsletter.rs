//! The deployment's newsletter (`Newsletter.tsx`), for holders of Send newsletters: the posts,
//! newest first, drafts and the archive of those sent; a draft written in Markdown, previewed,
//! sent as a test to the sender's own verified address, and sent to every subscriber behind a
//! confirmation, after which it is fixed.
//!
//! The preview draws the saved body's Markdown as a document is drawn, rather than the mail's
//! HTML the deployment answers (`NewsletterPost.html`), which this client has no way to show.

use super::parts::{read_failed, section};
use crate::failure::failure_text;
use crate::manage::{Send, failed, open_confirm_then};
use crate::markdown::{self, Clicked, Drawing};
use crate::message_text::{self, MessageText};
use crate::theme::ActiveTokens as _;
use aspen_client_api::NewsletterPost;
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_client_markup::links::message_link_url;
use aspen_client_markup::{Document, KnownHosts, documents};
use aspen_wire::message_enum::request::{NewsletterPostCreateRequest, NewsletterPostUpdateRequest};
use aspen_wire::{MessageId, NewsletterPostId};
use futures::FutureExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

const ID: &str = "admin-newsletter";

/// What the editor is doing while its buttons wait.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    Saving,
    Testing,
}

/// A post being written or read: its subject and Markdown body. A sent post shows, fixed.
struct Editor {
    /// The post as the deployment last answered it; `None` for a draft not yet saved.
    post: Option<NewsletterPost>,
    subject: Entity<InputState>,
    body: Entity<TextareaState>,
    pending: Option<Pending>,
    error: Option<String>,
    status: Option<String>,
    /// The saved body, parsed for the preview, with the text it was parsed from.
    preview: Option<(String, Document)>,
    _fields: [Subscription; 2],
}

impl Editor {
    fn sent(&self) -> bool {
        self.post
            .as_ref()
            .is_some_and(|post| post.sent_at.is_some())
    }

    fn typed(&self, cx: &App) -> (String, String) {
        (
            self.subject.read(cx).value().to_string(),
            self.body.read(cx).value().to_string(),
        )
    }

    /// Whether the fields hold other than what was saved; always for a draft not yet saved.
    fn unsaved(&self, cx: &App) -> bool {
        let (subject, body) = self.typed(cx);
        self.post
            .as_ref()
            .is_none_or(|post| post.subject != subject || post.body != body)
    }

    /// The saved body's Markdown, parsed once for each text it holds.
    fn preview(&mut self) -> Option<&Document> {
        let body = &self.post.as_ref()?.body;
        if self
            .preview
            .as_ref()
            .is_none_or(|(parsed, _)| parsed != body)
        {
            self.preview = Some((body.clone(), documents::document(body)));
        }
        self.preview.as_ref().map(|(_, document)| document)
    }
}

pub struct Newsletter {
    sync: Sync,
    io: Io,
    posts: Option<Vec<NewsletterPost>>,
    read_error: Option<String>,
    /// Why deleting a draft failed, said over the list.
    list_error: Option<String>,
    editor: Option<Editor>,
    /// What drawing the preview needs beyond its text, none of which a post uses: it names no
    /// one, and holds no spoilers.
    store: RecordStore,
    hosts: KnownHosts,
    revealed: HashSet<markdown::SpoilerKey>,
    _reading: Option<Task<()>>,
}

impl Newsletter {
    pub fn new(sync: Sync, io: Io, cx: &mut Context<Self>) -> Self {
        let mut newsletter = Newsletter {
            sync,
            io,
            posts: None,
            read_error: None,
            list_error: None,
            editor: None,
            store: RecordStore::new(Rc::new(|| 0)),
            hosts: KnownHosts::default(),
            revealed: HashSet::new(),
            _reading: None,
        };
        newsletter.reload(cx);
        newsletter
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self._reading = Some(cx.spawn(async move |view, cx| {
            let read = sync.newsletter_posts().await;
            let _ = view.update(cx, |view, cx| {
                match read {
                    Ok(posts) => {
                        view.posts = Some(posts);
                        view.read_error = None;
                    }
                    Err(error) => {
                        view.read_error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Opens `post` in the editor, or a new draft.
    fn open(&mut self, post: Option<NewsletterPost>, window: &mut Window, cx: &mut Context<Self>) {
        let max = self.sync.client().known_limits();
        let (subject_text, body_text) = post
            .as_ref()
            .map(|post| (post.subject.clone(), post.body.clone()))
            .unwrap_or_default();
        let sent = post.as_ref().is_some_and(|post| post.sent_at.is_some());
        let subject = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(subject_text, window, cx);
            input.set_disabled(sent, cx);
            input
        });
        let body = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(12, 24);
            input.set_value(body_text, window, cx);
            input.set_disabled(sent, cx);
            input
        });
        let subject_max = max.map(|limits| limits.newsletter_subject_chars);
        let body_max = max.map(|limits| limits.newsletter_body_chars);
        let fields = [
            cx.subscribe_in(&subject, window, move |view, input, event, window, cx| {
                if let InputEvent::Change = event {
                    if let Some(cut) =
                        crate::edit_profile::within(&input.read(cx).value(), subject_max)
                    {
                        input.update(cx, |input, cx| input.set_value(cut, window, cx));
                    }
                    view.edited(cx);
                }
            }),
            cx.subscribe_in(&body, window, move |view, input, event, window, cx| {
                if let InputEvent::Change = event {
                    if let Some(cut) =
                        crate::edit_profile::within(&input.read(cx).value(), body_max)
                    {
                        input.update(cx, |input, cx| input.set_value(cut, window, cx));
                    }
                    view.edited(cx);
                }
            }),
        ];
        self.editor = Some(Editor {
            post,
            subject,
            body,
            pending: None,
            error: None,
            status: None,
            preview: None,
            _fields: fields,
        });
        self.list_error = None;
        cx.notify();
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor {
            editor.status = None;
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.reload(cx);
    }

    /// Saves the draft, new or changed, then runs `then` with what was saved.
    fn save(
        &mut self,
        then: impl FnOnce(&mut Newsletter, NewsletterPostId, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let (subject, body) = editor.typed(cx);
        editor.pending = Some(Pending::Saving);
        editor.error = None;
        editor.status = None;
        let sync = self.sync.clone();
        let post = editor.post.as_ref().map(|post| post.id);
        cx.spawn(async move |view, cx| {
            let saved = match post {
                None => {
                    sync.create_newsletter_post(&NewsletterPostCreateRequest { subject, body })
                        .await
                }
                Some(post) => {
                    let change = NewsletterPostUpdateRequest {
                        subject: Some(subject),
                        body: Some(body),
                    };
                    sync.update_newsletter_post(post, &change).await
                }
            };
            let _ = view.update(cx, |view, cx| {
                let base = view.sync.client().base_url().to_owned();
                let Some(editor) = &mut view.editor else {
                    return;
                };
                editor.pending = None;
                match saved {
                    Ok(post) => {
                        let id = post.id;
                        editor.post = Some(post);
                        editor.status = Some(tr::email::draft_saved());
                        then(view, id, cx);
                    }
                    Err(error) => editor.error = Some(failure_text(&error, &base)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Mails the post to the caller alone, saving it first when it holds changes.
    fn test(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        match (&editor.post, editor.unsaved(cx)) {
            (Some(post), false) => {
                let post = post.id;
                self.send_test(post, cx);
            }
            _ => self.save(|view, post, cx| view.send_test(post, cx), cx),
        }
    }

    fn send_test(&mut self, post: NewsletterPostId, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.pending = Some(Pending::Testing);
        editor.error = None;
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let done = sync.test_newsletter_post(post).await;
            let _ = view.update(cx, |view, cx| {
                let base = view.sync.client().base_url().to_owned();
                let Some(editor) = &mut view.editor else {
                    return;
                };
                editor.pending = None;
                match done {
                    Ok(()) => editor.status = Some(tr::email::test_sent()),
                    Err(error) => editor.error = Some(failure_text(&error, &base)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks before sending the post to every subscriber, then reads it again as sent.
    fn send_to_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(post) = self.editor.as_ref().and_then(|editor| editor.post.clone()) else {
            return;
        };
        let id = post.id;
        let work: Send<()> = Rc::new(move |sync, ()| {
            async move { sync.send_newsletter_post(id).await.map(|_| ()) }.boxed_local()
        });
        let view = cx.entity().downgrade();
        open_confirm_then(
            &self.sync,
            tr::email::send_heading().into(),
            tr::email::send_hint(&post.subject).into(),
            tr::email::send_to_all().into(),
            None,
            work,
            Rc::new(move |_, cx| {
                let _ = view.update(cx, |view, cx| view.reread(id, tr::email::post_queued(), cx));
            }),
            window,
            cx,
        );
    }

    /// Reads the post open again, saying `status` once it arrives.
    fn reread(&mut self, post: NewsletterPostId, status: String, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        cx.spawn(async move |view, cx| {
            let read = sync.newsletter_post(post).await;
            let _ = view.update(cx, |view, cx| view.reread_landed(read, status, cx));
        })
        .detach();
    }

    /// Lands a post read again in the editor, if it is still open on it.
    fn reread_landed(
        &mut self,
        read: Result<NewsletterPost, aspen_client_core::net::Error>,
        status: String,
        cx: &mut Context<Self>,
    ) {
        let base = self.sync.client().base_url().to_owned();
        let Some(editor) = &mut self.editor else {
            return;
        };
        match read {
            Ok(post) => {
                if editor.post.as_ref().is_some_and(|open| open.id == post.id) {
                    let sent = post.sent_at.is_some();
                    editor.post = Some(post);
                    editor.status = Some(status);
                    editor
                        .subject
                        .update(cx, |input, cx| input.set_disabled(sent, cx));
                    editor
                        .body
                        .update(cx, |input, cx| input.set_disabled(sent, cx));
                }
            }
            Err(error) => editor.error = Some(failure_text(&error, &base)),
        }
        cx.notify();
    }

    fn delete(&self, post: &NewsletterPost, window: &mut Window, cx: &mut Context<Self>) {
        let id = post.id;
        let work: Send<()> = Rc::new(move |sync, ()| {
            async move { sync.delete_newsletter_post(id).await }.boxed_local()
        });
        let view = cx.entity().downgrade();
        open_confirm_then(
            &self.sync,
            tr::email::delete_post_heading().into(),
            tr::email::delete_post_hint(&post.subject).into(),
            tr::email::delete_post().into(),
            None,
            work,
            Rc::new(move |_, cx| {
                let _ = view.update(cx, |view, cx| view.reload(cx));
            }),
            window,
            cx,
        );
    }

    /// The line under a post's subject: when it was edited, or sent and to how many.
    fn when(&self, post: &NewsletterPost) -> String {
        let at = |at: chrono::DateTime<chrono::Utc>| {
            figures::instant(self.io.local_time(at.timestamp_millis()))
        };
        match (post.sent_at, post.queued_at) {
            (None, _) => tr::email::draft_edited(at(post.updated_at)),
            (Some(sent), None) => tr::email::post_sending(at(sent), post.recipients),
            (Some(sent), Some(_)) => tr::email::post_sent(at(sent), post.recipients),
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(posts) = &self.posts else {
            return Skeleton::new().h(px(56.)).w_full().into_any_element();
        };
        if posts.is_empty() {
            return super::parts::note(format!("{ID}-none"), tr::email::no_posts(), cx);
        }
        let tokens = cx.tokens();
        v_flex()
            .id(SharedString::from(format!("{ID}-posts")))
            .role(Role::List)
            .aria_label(tr::email::newsletter_title())
            .gap_2()
            .children(failed(
                format!("{ID}-list-failed"),
                self.list_error.clone(),
                cx,
            ))
            .children(posts.iter().map(|post| {
                let id = post.id;
                let draft = post.sent_at.is_none();
                let open = post.clone();
                let delete = post.clone();
                h_flex()
                    .id(SharedString::from(format!("{ID}-post-{}", id.0)))
                    .test_support()
                    .role(Role::ListItem)
                    .aria_label(post.subject.clone())
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(tokens.line)
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(post.subject.clone()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(tokens.ink_muted)
                                    .child(self.when(post)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new(SharedString::from(format!("{ID}-open-{}", id.0)))
                                    .outline()
                                    .small()
                                    .label(if draft {
                                        tr::email::edit_post()
                                    } else {
                                        tr::email::view_post()
                                    })
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.open(Some(open.clone()), window, cx)
                                    })),
                            )
                            .children(draft.then(|| {
                                Button::new(SharedString::from(format!("{ID}-delete-{}", id.0)))
                                    .outline()
                                    .small()
                                    .label(tr::email::delete_post())
                                    .text_color(tokens.danger)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.list_error = None;
                                        view.delete(&delete, window, cx)
                                    }))
                            })),
                    )
            }))
            .into_any_element()
    }

    fn editor(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let Some(editor) = &self.editor else {
            return div().into_any_element();
        };
        let sent = editor.sent();
        let unsaved = editor.unsaved(cx);
        let pending = editor.pending;
        let saved = editor.post.is_some();
        let busy = pending.is_some();
        let form = v_flex()
            .id(SharedString::from(format!("{ID}-editor")))
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::email::post_subject()),
                    )
                    .child(Input::new(&editor.subject).aria_label(tr::email::post_subject())),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::email::post_body()),
                    )
                    .child(Textarea::new(&editor.body).aria_label(tr::email::post_body()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.ink_muted)
                            .child(tr::email::post_body_hint()),
                    ),
            )
            .children(failed(format!("{ID}-failed"), editor.error.clone(), cx))
            .children(
                editor
                    .status
                    .clone()
                    .filter(|_| editor.error.is_none())
                    .map(|status| {
                        div()
                            .id(SharedString::from(format!("{ID}-status")))
                            .test_support()
                            .role(Role::Status)
                            .aria_label(status.clone())
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .child(status)
                    }),
            );
        let (subject, body) = editor.typed(cx);
        let filled = !subject.trim().is_empty() && !body.trim().is_empty();
        let buttons = h_flex()
            .flex_wrap()
            .gap_2()
            .children((!sent).then(|| {
                Button::new(SharedString::from(format!("{ID}-save")))
                    .primary()
                    .small()
                    .label(if pending == Some(Pending::Saving) {
                        tr::email::saving()
                    } else {
                        tr::email::save_draft()
                    })
                    .disabled(busy || !unsaved || !filled)
                    .on_click(cx.listener(|view, _, _, cx| view.save(|_, _, _| {}, cx)))
            }))
            .children((!sent).then(|| {
                Button::new(SharedString::from(format!("{ID}-test")))
                    .outline()
                    .small()
                    .label(if pending == Some(Pending::Testing) {
                        tr::email::sending_test()
                    } else {
                        tr::email::send_test()
                    })
                    .disabled(busy || !filled)
                    .on_click(cx.listener(|view, _, _, cx| view.test(cx)))
            }))
            .children((!sent).then(|| {
                Button::new(SharedString::from(format!("{ID}-send")))
                    .outline()
                    .small()
                    .label(tr::email::send_to_all())
                    .disabled(busy || !saved || unsaved)
                    .on_click(cx.listener(|view, _, window, cx| view.send_to_all(window, cx)))
            }))
            .child(
                Button::new(SharedString::from(format!("{ID}-back")))
                    .outline()
                    .small()
                    .label(tr::email::back_to_posts())
                    .on_click(cx.listener(|view, _, _, cx| view.close(cx))),
            );
        let save_first = (!sent && saved && unsaved)
            .then(|| super::parts::note(format!("{ID}-save-first"), tr::email::save_first(), cx));
        let mut shown = v_flex()
            .gap_4()
            .child(form)
            .child(buttons)
            .children(save_first);
        if !unsaved {
            let editor = self.editor.as_mut().expect("the editor is open");
            if let Some(document) = editor.preview() {
                let drawing = Drawing {
                    message: MessageId(uuid::Uuid::nil()),
                    store: &self.store,
                    community: None,
                    hosts: &self.hosts,
                    revealed: &self.revealed,
                    on_click: Rc::new(|clicked, _, cx| match clicked {
                        Clicked::Open { href, .. } => {
                            if let Some(url) = message_link_url(&href) {
                                cx.open_url(&url);
                            }
                        }
                        // A post's text is drawn without spoilers.
                        Clicked::Reveal(_) => {}
                    }),
                    sync: None,
                    loopback: false,
                    text: MessageText::default(),
                };
                shown = shown.child(
                    v_flex()
                        .id(SharedString::from(format!("{ID}-preview")))
                        .test_support()
                        .role(Role::Region)
                        .aria_label(tr::email::preview())
                        .gap_2()
                        .child(super::parts::subheading(
                            &format!("{ID}-preview-heading"),
                            tr::email::preview(),
                            cx,
                        ))
                        .child(
                            div()
                                .p_4()
                                .rounded_md()
                                .border_1()
                                .border_color(tokens.line)
                                .bg(tokens.surface)
                                .text_size(message_text::BODY)
                                .child(markdown::body(document, &drawing, cx)),
                        ),
                );
            }
        }
        shown.into_any_element()
    }
}

impl Render for Newsletter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut shown = section(
            ID,
            tr::email::newsletter_title(),
            Some(tr::email::newsletter_admin_hint()),
            cx,
        );
        if self.editor.is_some() {
            return shown.child(self.editor(cx));
        }
        shown = shown.child(
            h_flex().child(
                Button::new(SharedString::from(format!("{ID}-new")))
                    .primary()
                    .small()
                    .label(tr::email::new_post())
                    .on_click(cx.listener(|view, _, window, cx| view.open(None, window, cx))),
            ),
        );
        if let Some(error) = self.read_error.clone() {
            let view = cx.entity().downgrade();
            shown = shown.child(read_failed(
                ID,
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            ));
        }
        shown.child(self.list(cx))
    }
}
