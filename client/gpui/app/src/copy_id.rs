//! The ID wizard's controls (`CopyId.tsx`): while developer mode and the wizard are on
//! (`PreferenceStore::id_wizard`), everything with an id offers to copy it, last among its
//! controls so those used every day keep their places whether it is on or off. A button says for
//! a moment that it copied; a menu's entry says nothing, its menu having closed.

use crate::icons::Icon;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use std::time::Duration;

/// How long a copy button says it copied before it offers to copy again (`COPIED_MS`).
const COPIED: Duration = Duration::from_millis(1500);

/// What an id belongs to, as the wizard names it: "Copy message ID" (`bots.idOf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdThing {
    User,
    Message,
    Channel,
    Thread,
    Dm,
    Category,
    Community,
    Role,
    Poll,
    Invite,
    Bot,
    LogEntry,
    VoiceServer,
    FileOffer,
    RegistrationInvite,
    DeploymentRole,
    Attachment,
}

impl IdThing {
    pub fn name(self) -> String {
        use tr::bots::id_of;
        match self {
            IdThing::User => id_of::user(),
            IdThing::Message => id_of::message(),
            IdThing::Channel => id_of::channel(),
            IdThing::Thread => id_of::thread(),
            IdThing::Dm => id_of::dm(),
            IdThing::Category => id_of::category(),
            IdThing::Community => id_of::community(),
            IdThing::Role => id_of::role(),
            IdThing::Poll => id_of::poll(),
            IdThing::Invite => id_of::invite(),
            IdThing::Bot => id_of::bot(),
            IdThing::LogEntry => id_of::log_entry(),
            IdThing::VoiceServer => id_of::voice_server(),
            IdThing::FileOffer => id_of::file_offer(),
            IdThing::RegistrationInvite => id_of::registration_invite(),
            IdThing::DeploymentRole => id_of::deployment_role(),
            IdThing::Attachment => id_of::attachment(),
        }
    }
}

/// Whether the wizard is on for the account `sync` is signed in to.
pub fn on(sync: &Sync) -> bool {
    sync.preferences().id_wizard()
}

/// `menu` with the wizard's entry for `id` at its end, while the wizard is on.
pub fn menu_item(menu: PopupMenu, sync: &Sync, id: uuid::Uuid, thing: IdThing) -> PopupMenu {
    if !on(sync) {
        return menu;
    }
    menu.item(
        PopupMenuItem::new(tr::bots::copy_id(thing.name()))
            .icon(Icon::IdentificationCard)
            .on_click(move |_, _, cx| copy(id, cx)),
    )
}

/// Copies `id` as the API writes it, its bare UUID, never as an id type's `Display` names it for
/// logs.
pub fn copy(id: uuid::Uuid, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
}

/// Whether a copy button copied a moment ago, and what lets that go.
#[derive(Default)]
struct Copied {
    copied: bool,
    _reset: Option<Task<()>>,
}

/// The wizard's button for one record, its name in its tooltip. Draw it only while [`on`].
#[derive(IntoElement)]
pub struct CopyIdButton {
    id: ElementId,
    value: String,
    thing: IdThing,
}

impl CopyIdButton {
    /// `value` is copied as [`copy`] copies it.
    pub fn new(id: impl Into<ElementId>, value: uuid::Uuid, thing: IdThing) -> Self {
        CopyIdButton {
            id: id.into(),
            value: value.to_string(),
            thing,
        }
    }

    /// For what is known by a code rather than a UUID (an invite, a registration invite), copied
    /// as it is.
    pub fn code(id: impl Into<ElementId>, code: &str, thing: IdThing) -> Self {
        CopyIdButton {
            id: id.into(),
            value: code.to_owned(),
            thing,
        }
    }
}

impl RenderOnce for CopyIdButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Copied::default());
        let copied = state.read(cx).copied;
        let name = self.thing.name();
        let label = if copied {
            tr::bots::copied_id(name)
        } else {
            tr::bots::copy_id(name)
        };
        let icon = if copied {
            Icon::Check
        } else {
            Icon::IdentificationCard
        };
        let value = self.value;
        Button::new(self.id)
            .ghost()
            .small()
            .icon(icon)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                state.update(cx, |state, cx| {
                    state.copied = true;
                    state._reset = Some(cx.spawn(async move |state, cx| {
                        cx.background_executor().timer(COPIED).await;
                        let _ = state.update(cx, |state, cx| {
                            state.copied = false;
                            cx.notify();
                        });
                    }));
                    cx.notify();
                });
            })
            .tooltip(label.clone())
            .accessibility_label(label)
    }
}
