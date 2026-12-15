//! Registration invites (`RegistrationInvites.tsx`), for holders of Manage registration invites:
//! making one, which shows its link and QR code at once, and listing and revoking them, each with
//! its link and QR code. A dual invite also joins a community, named beside it; only communities
//! where the caller may make invites are offered, since the community invite is their own.

use super::parts::{
    Cell, Head, Read, TableShape, Width, note, read_failed, section, status, table, typed,
    typed_count,
};
use crate::copy_id::{CopyIdButton, IdThing};
use crate::edit_profile::within;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{Send, failed, open_confirm_then};
use crate::named_menu::NamedDropdownMenu as _;
use crate::qr::invite_qr;
use crate::theme::ActiveTokens as _;
use aspen_client_api::{RegistrationInvite, RegistrationInviteRequest};
use aspen_client_core::admin::{RegistrationExpiry, RegistrationInviteState};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::invite_links::registration_path;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::permissions::Permissions;
use futures::FutureExt as _;
use gpui_kit::component::Icon as KitIcon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

const ID: &str = "admin-invites";

/// How long a copy button says it copied.
const COPIED: Duration = Duration::from_millis(1500);

pub struct Invites {
    sync: Sync,
    io: Io,
    read: Read<Vec<RegistrationInvite>>,
    /// Whether registering takes an invite, from the overview, for the section's hint; `None`
    /// until known, or where the caller may not read the overview.
    required: Option<bool>,
    /// Where links point, once the deployment's profile has said.
    share: Option<String>,
    uses: Entity<InputState>,
    expiry: RegistrationExpiry,
    note: Entity<InputState>,
    /// The community a dual invite joins.
    community: Option<CommunityId>,
    pending: bool,
    error: Option<String>,
    /// The invite whose link was copied a moment ago.
    copied: Option<(String, Task<()>)>,
    _reads: Vec<Task<()>>,
    _note: Subscription,
}

fn read_of(view: &mut Invites) -> &mut Read<Vec<RegistrationInvite>> {
    &mut view.read
}

impl Invites {
    pub fn new(sync: Sync, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let uses = super::parts::input_of("1", window, cx);
        let note =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr::admin::note_placeholder()));
        let max = sync
            .client()
            .known_limits()
            .map(|limits| limits.registration_invite_note_chars);
        let watch = cx.subscribe_in(&note, window, move |_, input, event, window, cx| {
            if let InputEvent::Change = event
                && let Some(cut) = within(&input.read(cx).value(), max)
            {
                input.update(cx, |input, cx| input.set_value(cut, window, cx));
            }
        });
        let mut reads = Vec::new();
        {
            let sync = sync.clone();
            reads.push(cx.spawn(async move |view, cx| {
                let base = sync.share_base().await;
                let _ = view.update(cx, |view, cx| {
                    view.share = Some(base);
                    cx.notify();
                });
            }));
        }
        if super::held(&sync).contains(&DeploymentPermission::ViewDashboard) {
            let sync = sync.clone();
            reads.push(cx.spawn(async move |view, cx| {
                // Without the overview the hint is the one that holds whether or not an invite
                // is required, as the TypeScript client's is.
                let Ok(overview) = sync.admin_overview().await else {
                    return;
                };
                let _ = view.update(cx, |view, cx| {
                    view.required = Some(overview.registration_invite_required);
                    cx.notify();
                });
            }));
        }
        let mut view = Invites {
            sync,
            io,
            read: Read::default(),
            required: None,
            share: None,
            uses,
            expiry: RegistrationExpiry::Week,
            note,
            community: None,
            pending: false,
            error: None,
            copied: None,
            _reads: reads,
            _note: watch,
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = {
            let sync = sync.clone();
            async move { sync.registration_invites().await }
        };
        self.read.start(cx, &sync, read_of, load);
    }

    fn link(&self, code: &str) -> Option<String> {
        Some(self.share.clone()? + &registration_path(code))
    }

    /// The most uses an invite may be given, as the deployment's limits say.
    fn most_uses(&self) -> i64 {
        self.sync
            .client()
            .known_limits()
            .map_or(i64::from(i32::MAX), |limits| {
                i64::from(limits.registration_invite_uses)
            })
    }

    /// The communities a dual invite may join: those where the caller may make invites.
    fn communities(&self) -> Vec<(CommunityId, String)> {
        let store = self.sync.store();
        store
            .communities()
            .into_iter()
            .filter(|community| {
                store
                    .access(community.id)
                    .is_some_and(|access| access.has(Permissions::CREATE_INVITES))
            })
            .map(|community| (community.id, community.name.clone()))
            .collect()
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uses) = typed_count(&self.uses, 1, self.most_uses(), cx)
            .and_then(|uses| i32::try_from(uses).ok())
        else {
            return;
        };
        let note = typed(&self.note, cx);
        let note = if note.is_empty() {
            None
        } else {
            match note.parse() {
                Ok(note) => Some(note),
                Err(_) => return,
            }
        };
        let request = RegistrationInviteRequest {
            community: self.community,
            expires_in_seconds: self.expiry.seconds(),
            max_uses: Some(uses),
            note,
        };
        self.pending = true;
        self.error = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |view, cx| {
            let made = sync.create_registration_invite(&request).await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.pending = false;
                match made {
                    Ok(invite) => {
                        view.note
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        view.reload(cx);
                        view.show_qr(&invite.code, window, cx);
                    }
                    Err(error) => {
                        view.error = Some(failure_text(&error, view.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy(&mut self, code: String, cx: &mut Context<Self>) {
        let Some(link) = self.link(&code) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(link));
        let reset = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = view.update(cx, |view, cx| {
                view.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((code, reset));
        cx.notify();
    }

    /// Opens a dialog with the invite's link and QR code.
    fn show_qr(&self, code: &str, window: &mut Window, cx: &mut App) {
        let Some(link) = self.link(code) else {
            return;
        };
        let (io, code) = (self.io.clone(), code.to_owned());
        let title = tr::qr::invite_label(&code);
        // A link and a picture of it: nothing for Enter to do.
        let enter = crate::dialogs::Enter::Nothing;
        crate::dialogs::open(window, cx, enter, move |dialog, window, cx| {
            dialog.title(title.clone()).w(px(420.)).child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .id("registration-invite-link")
                            .test_support()
                            .role(Role::Note)
                            .aria_label(link.clone())
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(cx.tokens().surface_sunken)
                            .font_family(crate::fonts::CODE_FAMILY)
                            .text_xs()
                            .child(link.clone()),
                    )
                    .children(invite_qr(
                        "registration-invite-qr",
                        &io,
                        &link,
                        tr::qr::invite_label(&code),
                        format!("aspen-registration-{code}"),
                        window,
                    )),
            )
        });
    }

    fn revoke(&self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let work: Send<()> = Rc::new({
            let code = code.clone();
            move |sync: Sync, ()| {
                let code = code.clone();
                async move { sync.revoke_registration_invite(&code).await }.boxed_local()
            }
        });
        open_confirm_then(
            &self.sync,
            tr::admin::revoke_heading().into(),
            tr::admin::revoke_hint(&code).into(),
            tr::admin::revoke().into(),
            Some(tr::admin::revoking().into()),
            work,
            Rc::new(move |_, cx| {
                let _ = view.update(cx, |view, cx| view.reload(cx));
            }),
            window,
            cx,
        );
    }

    fn form(&self, cx: &mut Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let label = |text: String| div().text_sm().font_weight(FontWeight::MEDIUM).child(text);
        let uses_valid = typed_count(&self.uses, 1, self.most_uses(), cx).is_some();
        let view = cx.entity().downgrade();
        let expiry = super::parts::choice_row(
            "invite-expiry",
            tr::admin::expires(),
            RegistrationExpiry::ALL
                .into_iter()
                .map(|expiry| (expiry, expiry_name(expiry)))
                .collect(),
            self.expiry,
            move |expiry, _, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.expiry = expiry;
                    cx.notify();
                });
            },
        );
        let communities = self.communities();
        let community = (!communities.is_empty()).then(|| {
            let chosen = self
                .community
                .and_then(|id| communities.iter().find(|(each, _)| *each == id))
                .map_or_else(tr::qr::dual_no_community, |(_, name)| name.clone());
            let view = cx.entity().downgrade();
            v_flex()
                .gap_1()
                .child(label(tr::qr::dual_community()))
                .child(
                    h_flex().child(
                        Button::new("invite-community")
                            .outline()
                            .label(chosen)
                            .icon(KitIcon::new(Icon::CaretDown).small())
                            .named_menu(tr::qr::dual_community(), move |menu, _, _| {
                                let choices = std::iter::once((None, tr::qr::dual_no_community()))
                                    .chain(
                                        communities
                                            .iter()
                                            .map(|(id, name)| (Some(*id), name.clone())),
                                    );
                                choices.fold(menu, |menu, (id, name)| {
                                    let view = view.clone();
                                    menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            view.community = id;
                                            cx.notify();
                                        });
                                    }))
                                })
                            }),
                    ),
                )
        });
        v_flex()
            .id("invite-create-form")
            .role(Role::Form)
            .aria_label(tr::admin::new_invite())
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_raised)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(
                        v_flex()
                            .w(px(128.))
                            .gap_1()
                            .child(label(tr::admin::uses()))
                            .child(
                                gpui_kit::component::input::Input::new(&self.uses)
                                    .id("invite-uses")
                                    .aria_label(tr::admin::uses()),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(label(tr::admin::expires()))
                            .child(expiry),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(200.))
                            .gap_1()
                            .child(label(tr::admin::note()))
                            .child(
                                gpui_kit::component::input::Input::new(&self.note)
                                    .id("invite-note")
                                    .aria_label(tr::admin::note()),
                            ),
                    ),
            )
            .children(community)
            .children(failed("invite-create-failed", self.error.clone(), cx))
            .child(
                h_flex().child(
                    Button::new("invite-create")
                        .primary()
                        .small()
                        .label(if self.pending {
                            tr::admin::creating()
                        } else {
                            tr::admin::create()
                        })
                        .disabled(self.pending || !uses_valid)
                        .on_click(cx.listener(|view, _, window, cx| view.create(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn row(
        &self,
        at: usize,
        invite: &RegistrationInvite,
        cx: &mut Context<Self>,
    ) -> (ElementId, Vec<Cell>) {
        let tokens = cx.tokens();
        let state = RegistrationInviteState::of(invite, self.read.at_ms);
        let (icon, color, said) = match state {
            RegistrationInviteState::Revoked => {
                (Icon::Prohibit, tokens.danger, tr::admin::revoked())
            }
            RegistrationInviteState::UsedUp => (
                Icon::UserCircleCheck,
                tokens.ink_muted,
                tr::admin::used_up(),
            ),
            RegistrationInviteState::Expired => {
                (Icon::ClockCountdown, tokens.away, tr::admin::expired())
            }
            RegistrationInviteState::Usable => {
                (Icon::CheckCircle, tokens.online, tr::admin::usable())
            }
        };
        let code = invite.code.clone();
        // While the dual invite still makes accounts, a community invite that no longer works
        // is called out, since those accounts would join nothing.
        let joins = invite.community.as_ref().map(|community| {
            let gone = invite.usable && !community.usable;
            let text = if gone {
                tr::qr::dual_joins_gone(&community.name)
            } else {
                tr::qr::dual_joins(&community.name)
            };
            (text, gone)
        });
        let note_text = invite.note.clone().unwrap_or_default();
        let note_said = [
            Some(note_text.as_str()),
            joins.as_ref().map(|(text, _)| text.as_str()),
        ]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        let joins = joins.map(|(text, gone)| {
            div()
                .text_xs()
                .text_color(if gone {
                    tokens.danger
                } else {
                    tokens.ink_muted
                })
                .child(text)
        });
        let usable = invite.usable;
        let copied = self
            .copied
            .as_ref()
            .is_some_and(|(copied, _)| *copied == code);
        let actions = h_flex()
            .justify_end()
            .flex_wrap()
            .gap_1()
            .when(usable, |actions| {
                let (copy_code, qr_code, revoke_code) = (code.clone(), code.clone(), code.clone());
                actions
                    .child(
                        Button::new(("invite-copy", at))
                            .ghost()
                            .small()
                            .icon(KitIcon::new(Icon::Copy))
                            .label(if copied {
                                tr::admin::copied()
                            } else {
                                tr::admin::copy_link()
                            })
                            .disabled(self.share.is_none())
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.copy(copy_code.clone(), cx)),
                            ),
                    )
                    .child(
                        Button::new(("invite-qr", at))
                            .ghost()
                            .small()
                            .icon(KitIcon::new(Icon::QrCode))
                            .label(tr::qr::qr_code())
                            .accessibility_label(tr::qr::invite_label(&code))
                            .disabled(self.share.is_none())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.show_qr(&qr_code, window, cx)
                            })),
                    )
                    .child(
                        Button::new(("invite-revoke", at))
                            .ghost()
                            .small()
                            .danger()
                            .label(tr::admin::revoke())
                            .accessibility_label(tr::admin::revoke_label(&code))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.revoke(revoke_code.clone(), window, cx)
                            })),
                    )
            })
            .when(crate::copy_id::on(&self.sync), |actions| {
                actions.child(CopyIdButton::code(
                    ("invite-id", at),
                    &code,
                    IdThing::RegistrationInvite,
                ))
            });
        let created = figures::day(self.io.local_time(invite.created_at.timestamp_millis()));
        let expires = invite
            .expires_at
            .map_or_else(tr::admin::expiry::never, |at| {
                figures::instant(self.io.local_time(at.timestamp_millis()))
            });
        (
            ElementId::from(SharedString::from(format!("invite-{code}"))),
            vec![
                Cell::labelled(
                    div()
                        .font_family(crate::fonts::CODE_FAMILY)
                        .child(code.clone()),
                    code.clone(),
                ),
                Cell::labelled(status(icon, color, said.clone()), said),
                Cell::text(tr::admin::used(
                    figures::count(i64::from(invite.uses)),
                    figures::count(i64::from(invite.max_uses)),
                )),
                Cell::labelled(
                    v_flex()
                        .child(div().line_clamp(2).child(note_text))
                        .children(joins),
                    note_said,
                ),
                Cell::text(created),
                Cell::text(expires),
                Cell::element(actions),
            ],
        )
    }
}

fn expiry_name(expiry: RegistrationExpiry) -> String {
    match expiry {
        RegistrationExpiry::Never => tr::admin::expiry::never(),
        RegistrationExpiry::Day => tr::admin::expiry::day(),
        RegistrationExpiry::Week => tr::admin::expiry::week(),
        RegistrationExpiry::Month => tr::admin::expiry::month(),
    }
}

impl Render for Invites {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = if self.required == Some(false) {
            tr::admin::invites_hint_open()
        } else {
            tr::admin::invites_hint()
        };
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
        let invites = self.read.data.clone();
        let list = if invites.as_ref().is_some_and(Vec::is_empty) {
            note(format!("{ID}-none"), tr::admin::no_invites(), cx)
        } else {
            let rows = invites
                .iter()
                .flatten()
                .enumerate()
                .map(|(at, invite)| self.row(at, invite, cx))
                .collect();
            table(
                TableShape {
                    id: SharedString::from(format!("{ID}-table")),
                    label: tr::admin::invites(),
                    heads: vec![
                        Head::text(tr::admin::code(), Width::Fixed(180.)),
                        Head::text(tr::admin::status(), Width::Fixed(104.)),
                        Head::text(tr::admin::uses(), Width::Fixed(64.)).numeric(),
                        Head::text(tr::admin::note(), Width::Share(1.)),
                        Head::text(tr::admin::created(), Width::Fixed(104.)),
                        Head::text(tr::admin::expires(), Width::Fixed(136.)),
                        Head::text(tr::admin::actions(), Width::Share(1.6)),
                    ],
                    dimmed: false,
                    skeleton_rows: if invites.is_none() && self.read.error.is_none() {
                        3
                    } else {
                        0
                    },
                },
                rows,
                cx,
            )
        };
        section(ID, tr::admin::invites(), Some(hint), cx)
            .child(self.form(cx))
            .children(failure)
            .child(list)
    }
}
