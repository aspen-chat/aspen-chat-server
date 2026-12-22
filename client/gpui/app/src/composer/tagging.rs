//! Tagging in the message box (`useTagging`, `SuggestionList`): typing `@` offers the people of
//! the channel's community or DM, its roles, and `@everyone`, each only with the permission to
//! tag it there (`tag_suggestions`). The arrow keys choose, Enter or Tab picks, and Escape
//! dismisses; a picked tag shows as `@username` or `@Role` and is remembered as what it tags by
//! where it stands (`PickedText`). People come from the member sample, joined as the caller
//! types by a search of every member where the server lets them search, so a large community's
//! members can be tagged by name though the sample holds only those seen lately.
//!
//! The list is the box's one suggestion list (`completions`), which emoji completion shares. The
//! same search finds the people a command's argument may name (`commands`).

use super::completions::{Chosen, Row};
use super::field::{Field, Writes};
use crate::avatar::{AvatarSize, avatar};
use crate::icons::Icon;
use aspen_client_core::composer::picks::{PickKind, PickTarget, splice};
use aspen_client_core::composer::tags::{
    MAX_SUGGESTIONS, SuggestionKind, TagPlace, TagSuggestion, tag_suggestions,
};
use aspen_client_core::i18n::tr;
use aspen_client_core::store::RecordStore;
use aspen_client_markup::mentions::{Query, query_at};
use aspen_wire::message_enum::User;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CommunityId, UserId};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::time::Duration;

/// How long typing pauses before members are searched for.
const SEARCH_DELAY: Duration = Duration::from_millis(300);

/// What the box remembers of tagging between edits.
#[derive(Default)]
pub struct Tagging {
    /// The chosen suggestion, by its place in the list.
    pub(super) active: usize,
    /// Where the `@` word the list was dismissed at begins; it stays closed there.
    pub(super) dismissed_at: Option<usize>,
    /// The last search of the community's members: the text searched for, and those found,
    /// once the deployment answered.
    found: Option<(CommunityId, String, Vec<UserId>)>,
    searching: Option<(String, Task<()>)>,
}

impl Tagging {
    /// Forgets where the list was dismissed, once the box holds other text.
    pub fn reset(&mut self) {
        self.active = 0;
        self.dismissed_at = None;
    }
}

/// The completions offered at the caret.
pub struct Completions {
    pub query: Query,
    pub shown: Vec<TagSuggestion>,
    pub current: usize,
}

/// Whether the caller may search every member of a community by name: the server lets those
/// who act on members, and everyone else has the sample (`useMemberSearch`).
fn may_search(store: &RecordStore, community: CommunityId) -> bool {
    store.access(community).is_some_and(|access| {
        access.owner
            || access.moderator
            || access.held.intersects(
                Permissions::ASSIGN_ROLES
                    | Permissions::REMOVE_MEMBERS
                    | Permissions::MANAGE_CHANNELS
                    | Permissions::MANAGE_CATEGORIES,
            )
    })
}

impl Field {
    /// What the `@` word at the caret may complete to, unless the list was dismissed there or
    /// nothing fits.
    pub(super) fn tag_completions(&self, store: &RecordStore) -> Option<Completions> {
        let query = query_at(&self.written.text, self.caret)?;
        if self.tagging.dismissed_at == Some(query.start) {
            return None;
        }
        let community = self.community(store);
        let lowered = query.query.to_lowercase();
        let people = match community {
            Some(community) => self.members_for(store, community, &lowered),
            None => store
                .channel(self.channel)
                .map(|channel| {
                    channel
                        .recipients
                        .iter()
                        .filter_map(|user| store.user(*user))
                        .collect()
                })
                .unwrap_or_default(),
        };
        let nickname =
            |user: UserId| community.and_then(|community| store.nickname(community, user));
        let shown = tag_suggestions(
            &query.query,
            &TagPlace {
                people,
                roles: community
                    .map(|community| store.roles(community))
                    .unwrap_or_default(),
                nickname: &nickname,
                me: store.my_user_id(),
                permissions: store.channel_access(self.channel),
            },
        );
        if shown.is_empty() {
            return None;
        }
        let current = self.tagging.active.min(shown.len() - 1);
        Some(Completions {
            query,
            shown,
            current,
        })
    }

    /// The members of `community` a word typed as `lowered` may name: those the last search for
    /// it found, still members, then the sample, which may hold some of them again.
    pub(super) fn members_for<'a>(
        &self,
        store: &'a RecordStore,
        community: CommunityId,
        lowered: &str,
    ) -> Vec<&'a User> {
        let found: Vec<UserId> = match &self.tagging.found {
            Some((searched, text, found)) if *searched == community && *text == lowered.trim() => {
                found.clone()
            }
            Some(_) | None => Vec::new(),
        };
        found
            .iter()
            .filter(|user| store.member_roles(community, **user).is_some())
            .filter_map(|user| store.user(*user))
            .chain(store.members(community))
            .collect()
    }

    /// Searches the community's members for the `@` word being typed, or a command's argument
    /// naming someone, once typing pauses, where the caller may search.
    pub(super) fn search_members<H: Writes>(&mut self, cx: &mut Context<H>) {
        let (community, text) = {
            let store = self.sync.store();
            let Some(community) = self.community(&store) else {
                return;
            };
            let typed = if self.command_line() {
                self.person_typed(&store)
            } else {
                query_at(&self.written.text, self.caret).map(|query| query.query)
            };
            let Some(typed) = typed else {
                return;
            };
            let text = typed.to_lowercase().trim().to_owned();
            if text.is_empty() || !may_search(&store, community) {
                return;
            }
            (community, text)
        };
        let known = self
            .tagging
            .found
            .as_ref()
            .is_some_and(|(searched, found, _)| *searched == community && *found == text);
        let asked = self
            .tagging
            .searching
            .as_ref()
            .is_some_and(|(asking, _)| *asking == text);
        if known || asked {
            return;
        }
        let sync = self.sync.clone();
        let searching = text.clone();
        let task = cx.spawn(async move |host, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let found = sync.search_members(community, &text).await;
            let _ = host.update(cx, |host: &mut H, cx| {
                let tagging = &mut host.field_mut().tagging;
                tagging.searching = None;
                match found {
                    Ok(users) => {
                        let ids = users.iter().map(|user| user.id).collect();
                        tagging.found = Some((community, text, ids));
                        cx.notify();
                    }
                    // The sample stays offered; the search is tried again as the word changes.
                    Err(error) => log::warn!("searching members to tag failed: {error}"),
                }
            });
        });
        self.tagging.searching = Some((searching, task));
    }

    /// Writes `suggestion` over the `@` word and a space after it, remembered as what it tags,
    /// with the caret after the space.
    pub(super) fn pick_tag<H: 'static>(
        &mut self,
        query: Query,
        suggestion: TagSuggestion,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        let (start, end) = (query.start, self.caret);
        self.written = splice(
            &self.written,
            start,
            end,
            &suggestion.text,
            suggestion.target,
            " ",
        );
        self.caret = start + suggestion.text.len() + 1;
        self.tagging.active = 0;
        let text = format!("{} ", suggestion.text);
        self.input.update(cx, |input, cx| {
            input.set_selected_range(start..end, cx);
            input.replace(text, window, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// Puts `user`'s tag at the end of what is written, after a space when the text does not end
    /// in one, as though picked from the list (`useTagging`'s `insert`), and focuses the box
    /// with the caret after it: Mention, from a person's menu.
    pub fn insert_tag<H: 'static>(
        &mut self,
        user: UserId,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        let Some(name) = self
            .sync
            .store()
            .user(user)
            .map(|user| aspen_client_core::identity::username(user).to_owned())
        else {
            return;
        };
        let end = self.written.text.len();
        let gap = end > 0 && !self.written.text.ends_with(char::is_whitespace);
        let mut at = end;
        if gap {
            self.written = splice(&self.written, end, end, " ", None, "");
            at += 1;
        }
        let shown = format!("@{name}");
        let target = PickTarget {
            kind: PickKind::User,
            id: user.0.to_string(),
        };
        let inserted = format!("{}{shown} ", if gap { " " } else { "" });
        self.written = splice(&self.written, at, at, &shown, Some(target), " ");
        self.caret = at + shown.len() + 1;
        let caret = self.caret;
        self.input.update(cx, |input, cx| {
            input.set_selected_range(end..end, cx);
            input.replace(inserted, window, cx);
            input.set_selected_range(caret..caret, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// The rows of the list for `completions`, each with what picks it.
    pub(super) fn tag_rows(&self, completions: &Completions, cx: &App) -> Vec<Row> {
        let theme = cx.theme();
        completions
            .shown
            .iter()
            .take(MAX_SUGGESTIONS)
            .map(|suggestion| {
                let role = |icon: Icon| {
                    icon.sized(18.)
                        .text_color(theme.muted_foreground)
                        .into_any_element()
                };
                let (label, detail, leading) = match &suggestion.kind {
                    SuggestionKind::Person {
                        user,
                        called,
                        handle,
                    } => {
                        let icon = self.sync.store().user(*user).and_then(|user| user.icon);
                        (
                            called.clone(),
                            handle.clone(),
                            avatar(called, icon, AvatarSize::Sm, &self.sync, cx),
                        )
                    }
                    SuggestionKind::Role { name } => {
                        (format!("@{name}"), tr::tagging::role(), role(Icon::Users))
                    }
                    SuggestionKind::Everyone => (
                        "@everyone".to_owned(),
                        tr::tagging::everyone(),
                        role(Icon::UsersThree),
                    ),
                };
                Row {
                    label,
                    detail: Some(detail),
                    description: None,
                    leading,
                    chosen: Chosen::Tag(completions.query.clone(), suggestion.clone()),
                }
            })
            .collect()
    }
}
