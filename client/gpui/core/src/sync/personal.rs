//! Reads of the caller's own pages and of search: the activity feed a page at a time, and
//! message search a round at a time (`AspenSync.readActivity`, `searchMessages`).

use super::Sync;
use super::kept::LISTED_INCLUDES;
use crate::activity::{ACTIVITY_PAGE, ReadFilter};
use crate::net::Error;
use crate::notify_rules::ActivityView;
use crate::search::SEARCH_PAGE;
use aspen_client_api::operations::{self as ops, ReadActivityQuery, SearchMessagesQuery};
use aspen_client_api::{ActivityView as ApiView, MessageHolding, MessageInclude};
use aspen_wire::message_enum::Message;
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use std::cell::Cell;
use std::rc::Rc;

use super::kept::MessagePage;

/// What a search asks for. At least one of `text`, `holding`, `author`, and `mentions` is
/// given, or the deployment refuses it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageSearch {
    /// Words, in the syntax of web search engines.
    pub text: Option<String>,
    pub holding: Vec<MessageHolding>,
    pub author: Option<UserId>,
    /// Messages tagging this user by name: the caller, as that deployment knows them.
    pub mentions: Option<UserId>,
    pub community: Option<CommunityId>,
    pub channel: Option<ChannelId>,
}

/// One round's answer to a search: what it found, how far back it read (`None` before it has
/// read anything), and whether anything older is left to read.
#[derive(Debug, Clone)]
pub struct SearchPage {
    pub messages: Vec<Message>,
    pub searched_to: Option<MessageId>,
    pub more: bool,
}

/// Lets whoever started a search give it up: rounds already asked for are answered, and no
/// more are asked.
#[derive(Debug, Clone, Default)]
pub struct GiveUp(Rc<Cell<bool>>);

impl GiveUp {
    pub fn give_up(&self) {
        self.0.set(true);
    }

    pub fn given_up(&self) -> bool {
        self.0.get()
    }
}

impl Sync {
    /// A page of the caller's activity feed in `view` (`None` for what notifies them), narrowed
    /// by `filter`, only what is unread with `unread`: the first page, or the one `cursor`
    /// names. Its messages are stored with their authors, channels, files, polls, reactions,
    /// and read positions. A page may be short and not the last; the feed ends only where
    /// `next_cursor` is `None`.
    pub async fn read_activity(
        &self,
        view: Option<ActivityView>,
        filter: &ReadFilter,
        unread: bool,
        cursor: Option<String>,
    ) -> Result<MessagePage, Error> {
        let since = self.0.runtime.now_ms();
        let filter_view = view.and_then(|view| match view {
            ActivityView::Notifying => None,
            ActivityView::All => Some(ApiView::All),
            ActivityView::Mentions => Some(ApiView::Mentions),
            ActivityView::Dms => Some(ApiView::Dms),
            ActivityView::Threads => Some(ApiView::Threads),
        });
        let read = self
            .0
            .client
            .call(ops::read_activity(&ReadActivityQuery {
                filter_view,
                filter_community: filter.communities.clone(),
                filter_dms: Some(filter.dms),
                filter_unread: Some(unread),
                cursor,
                limit: Some(ACTIVITY_PAGE),
                include: Some(LISTED_INCLUDES.to_vec()),
            }))
            .await?;
        self.ingest_listed(&read.data, read.included, since);
        Ok(MessagePage {
            messages: read.data,
            next_cursor: read.next_cursor,
        })
    }

    /// One round of a search, older than `before` when given. A deployment reads only so far
    /// in one request, so a round may find nothing and still have more ([`SearchPage::more`]).
    pub async fn search_messages(
        &self,
        search: &MessageSearch,
        before: Option<MessageId>,
    ) -> Result<SearchPage, Error> {
        let since = self.0.runtime.now_ms();
        let read = self
            .0
            .client
            .call(ops::search_messages(&SearchMessagesQuery {
                filter_text: search.text.clone(),
                filter_community: search.community,
                filter_channel: search.channel,
                filter_author: search.author,
                filter_mentions: search.mentions,
                filter_has: (!search.holding.is_empty()).then(|| search.holding.clone()),
                before,
                limit: Some(SEARCH_PAGE),
                include: Some(vec![
                    MessageInclude::Authors,
                    MessageInclude::Memberships,
                    MessageInclude::Attachments,
                    MessageInclude::Polls,
                    MessageInclude::Channels,
                    MessageInclude::Reactions,
                ]),
            }))
            .await?;
        self.ingest_listed(&read.data, read.included, since);
        Ok(SearchPage {
            messages: read.data,
            searched_to: read.searched_to,
            more: read.more,
        })
    }

    /// Asks for rounds of a search, from `before`, until one finds a message or nothing is left
    /// to read (`searchUntilFound`), telling `on_round` how far back each empty round read, so
    /// the wait can say how far it has got. Stops asking once `give_up` is given up, answering
    /// the round it has. A failure is answered with how far the rounds before it read.
    pub async fn search_until_found(
        &self,
        search: &MessageSearch,
        before: Option<MessageId>,
        mut on_round: impl FnMut(MessageId),
        give_up: &GiveUp,
    ) -> Result<SearchPage, (Error, Option<MessageId>)> {
        let mut from = before;
        loop {
            let page = self
                .search_messages(search, from)
                .await
                .map_err(|error| (error, from))?;
            match page.searched_to {
                Some(searched_to)
                    if page.messages.is_empty() && page.more && !give_up.given_up() =>
                {
                    from = Some(searched_to);
                    on_round(searched_to);
                }
                _ => return Ok(page),
            }
        }
    }
}
