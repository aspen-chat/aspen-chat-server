//! A deployment's Privacy Policy or Terms of Use (`DocumentScreen`,
//! `client/docs/architecture/documents.md`), signed in or out, read afresh each time the page
//! opens. A deployment that has published none says so in words of the app's own; Aspen gives
//! no default.

use crate::markdown::{self, Clicked, Drawing};
use crate::message_text::{self, MessageText};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::operations::{GetDocumentHeaders, get_document};
use aspen_client_api::{DocumentKind, PublishedDocument};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::Client;
use aspen_client_core::store::RecordStore;
use aspen_client_io::Io;
use aspen_client_markup::links::message_link_url;
use aspen_client_markup::{Document, KnownHosts, documents};
use aspen_wire::MessageId;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// What the page holds of its document.
enum Read {
    Reading,
    Failed,
    /// The deployment has published none.
    Unpublished,
    Published {
        body: Document,
        /// The body as it was written, shown so if drawing it fails.
        source: String,
        /// When it was last published, as the reader's calendar writes the day.
        updated: Option<String>,
    },
}

pub struct DocumentPage {
    kind: DocumentKind,
    read: Read,
    /// What drawing the body needs beyond its text, none of which a document uses: it names
    /// no one, and its links are only web and mail addresses.
    store: RecordStore,
    hosts: KnownHosts,
    revealed: HashSet<markdown::SpoilerKey>,
    _read: Task<()>,
}

impl DocumentPage {
    /// Reads `kind` from `client`'s deployment; `io` says what day its date falls on here.
    pub fn new(kind: DocumentKind, client: Client, io: Io, cx: &mut Context<Self>) -> Self {
        let read = cx.spawn(async move |page, cx| {
            let read = client
                .call(get_document(&kind, &GetDocumentHeaders::default()))
                .await;
            let _ = page.update(cx, |page, cx| {
                page.read = match read {
                    Ok(PublishedDocument { body: None, .. }) => Read::Unpublished,
                    Ok(PublishedDocument {
                        body: Some(body),
                        updated_at,
                        ..
                    }) => Read::Published {
                        body: documents::document(&body),
                        source: body,
                        updated: updated_at.map(|at| {
                            let at = at.timestamp_millis();
                            i18n::long_date(io.local_time(at))
                        }),
                    },
                    Err(error) => {
                        log::warn!("reading the deployment's {kind:?}: {error}");
                        Read::Failed
                    }
                };
                cx.notify();
            });
        });
        DocumentPage {
            kind,
            read: Read::Reading,
            store: RecordStore::new(Rc::new(|| 0)),
            hosts: KnownHosts::default(),
            revealed: HashSet::new(),
            _read: read,
        }
    }

    /// The page's title, as the window is titled while it shows.
    pub fn title(&self) -> String {
        title(&self.kind)
    }
}

pub fn title(kind: &DocumentKind) -> String {
    match kind {
        DocumentKind::PrivacyPolicy => tr::documents::privacy_policy(),
        DocumentKind::TermsOfUse => tr::documents::terms_of_use(),
        // A kind a newer deployment names, which no link of this build opens.
        DocumentKind::Unrecognized => tr::documents::heading(),
    }
}

fn unpublished(kind: &DocumentKind) -> String {
    match kind {
        DocumentKind::PrivacyPolicy => tr::documents::no_privacy_policy(),
        DocumentKind::TermsOfUse => tr::documents::no_terms_of_use(),
        DocumentKind::Unrecognized => tr::documents::load_failed(),
    }
}

impl Render for DocumentPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let heading = div()
            .id("document-heading")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(self.title())
            .text_xl()
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.title())
            .test_support();
        let article = v_flex()
            .id("document")
            .role(Role::Article)
            .w_full()
            .max_w(rems(48.))
            .mx_auto()
            .p_6()
            .gap_4()
            .child(heading);
        let article = match &self.read {
            Read::Reading => article.child(
                v_flex()
                    .id("document-loading")
                    .role(Role::ProgressIndicator)
                    .aria_label(tr::loading())
                    .aria_busy(true)
                    .gap_2()
                    .children((0..6).map(|_| waiting::skeleton().h(px(16.)).w_full()))
                    .test_support(),
            ),
            Read::Failed => article.child(
                div()
                    .id("document-failed")
                    .role(Role::Alert)
                    .aria_label(tr::documents::load_failed())
                    .text_sm()
                    .text_color(theme.danger)
                    .child(tr::documents::load_failed())
                    .test_support(),
            ),
            Read::Unpublished => article.child(
                div()
                    .id("document-unpublished")
                    .aria_label(unpublished(&self.kind))
                    .child(unpublished(&self.kind))
                    .test_support(),
            ),
            Read::Published {
                body,
                source,
                updated,
            } => {
                let drawing = Drawing {
                    message: MessageId(uuid::Uuid::nil()),
                    store: &self.store,
                    community: None,
                    hosts: &self.hosts,
                    revealed: &self.revealed,
                    on_click: Rc::new(|clicked, _, cx| match clicked {
                        Clicked::Open { href, .. } => match message_link_url(&href) {
                            Some(url) => cx.open_url(&url),
                            None => log::info!(
                                "not opening a link that is not a web page or an address"
                            ),
                        },
                        // A document's text is drawn without spoilers, and outside any
                        // deployment's session, whose people its tags could show.
                        Clicked::Reveal(_) | Clicked::Person { .. } => {}
                    }),
                    sync: None,
                    loopback: false,
                    text: MessageText::default(),
                    mentions: &markdown::NO_MENTIONS,
                    channel: None,
                    pointed: None,
                    // The deployment's own words, whose links it vouches for.
                    links: true,
                };
                article
                    .children(updated.as_ref().map(|date| {
                        let updated = tr::documents::updated(date.clone());
                        div()
                            .id("document-updated")
                            .aria_label(updated.clone())
                            .text_sm()
                            .text_color(cx.tokens().ink_muted)
                            .child(updated)
                            .test_support()
                    }))
                    .child(
                        div()
                            .id("document-body")
                            .w_full()
                            .text_size(message_text::BODY)
                            .child(markdown::body(body, source, &drawing, cx))
                            .test_support(),
                    )
            }
        };
        div()
            .id("document-scroll")
            .role(Role::ScrollView)
            .size_full()
            .overflow_y_scroll()
            .child(article.test_support())
    }
}
