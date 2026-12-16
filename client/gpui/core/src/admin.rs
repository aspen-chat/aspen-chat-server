//! What the Administration Dashboard decides, as `src/features/admin` decides it in the
//! TypeScript client: which tabs the caller may open, who took a moderation log entry's action,
//! the caller's rank among the deployment's roles and what it lets them give, which permission a
//! chosen one includes, how a directory pages and sorts, and how report cases page and their
//! categories move. Every request is checked by the
//! deployment itself; these decide only what is offered.

use crate::i18n::tr;
use aspen_client_api::{
    ActorKind, AdminAccess, DeploymentPermissionInclusion, RegistrationInvite, ReportCaseList,
};
use aspen_wire::DeploymentRoleId;
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::DeploymentRole;
use std::collections::HashSet;

/// The dashboard's tabs, in its rail's order (`ADMIN_TABS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdminTab {
    Overview,
    Fleet,
    Invites,
    Roles,
    Reports,
    ReportCategories,
    Users,
    Communities,
    Settings,
    Newsletter,
    Federation,
    IdentityProviders,
    Plugins,
    Moderation,
    Transfers,
    Jobs,
}

impl AdminTab {
    pub const ALL: [AdminTab; 16] = [
        AdminTab::Overview,
        AdminTab::Fleet,
        AdminTab::Invites,
        AdminTab::Roles,
        AdminTab::Reports,
        AdminTab::ReportCategories,
        AdminTab::Users,
        AdminTab::Communities,
        AdminTab::Settings,
        AdminTab::Newsletter,
        AdminTab::Federation,
        AdminTab::IdentityProviders,
        AdminTab::Plugins,
        AdminTab::Moderation,
        AdminTab::Transfers,
        AdminTab::Jobs,
    ];

    /// The tab's segment of `/admin/{tab}`, as the web client's routes name it.
    pub fn segment(self) -> &'static str {
        match self {
            AdminTab::Overview => "overview",
            AdminTab::Fleet => "fleet",
            AdminTab::Invites => "invites",
            AdminTab::Roles => "roles",
            AdminTab::Reports => "reports",
            AdminTab::ReportCategories => "reportCategories",
            AdminTab::Users => "users",
            AdminTab::Communities => "communities",
            AdminTab::Settings => "settings",
            AdminTab::Newsletter => "newsletter",
            AdminTab::Federation => "federation",
            AdminTab::IdentityProviders => "identityProviders",
            AdminTab::Plugins => "plugins",
            AdminTab::Moderation => "moderation",
            AdminTab::Transfers => "transfers",
            AdminTab::Jobs => "jobs",
        }
    }

    /// The tab a segment of `/admin/{tab}` names; `None` for one that names none, as a link
    /// may not.
    pub fn of_segment(segment: &str) -> Option<AdminTab> {
        AdminTab::ALL
            .into_iter()
            .find(|tab| tab.segment() == segment)
    }
}

/// What the tab is called, in its rail and in a link to it (`adminTabLabel`).
pub fn tab_label(tab: AdminTab) -> String {
    match tab {
        AdminTab::Overview => tr::admin::overview(),
        AdminTab::Fleet => tr::admin::fleet(),
        AdminTab::Invites => tr::admin::invites(),
        AdminTab::Roles => tr::admin::deployment_roles(),
        AdminTab::Reports => tr::reports::title(),
        AdminTab::ReportCategories => tr::reports::categories_title(),
        AdminTab::Users => tr::admin::users(),
        AdminTab::Communities => tr::admin::communities(),
        AdminTab::Settings => tr::admin::settings(),
        AdminTab::Newsletter => tr::email::newsletter_title(),
        AdminTab::Federation => tr::federation::title(),
        AdminTab::IdentityProviders => tr::identity_providers::admin::title(),
        AdminTab::Plugins => tr::plugins::admin_tab(),
        AdminTab::Moderation => tr::admin::moderation_log(),
        AdminTab::Transfers => tr::admin::file_transfers(),
        AdminTab::Jobs => tr::admin::jobs(),
    }
}

/// What the caller holds across the deployment, to ask of.
pub struct Held<'a>(pub &'a HashSet<DeploymentPermission>);

impl Held<'_> {
    pub fn has(&self, permission: DeploymentPermission) -> bool {
        self.0.contains(&permission)
    }
}

/// Whether the dashboard is offered at all: the caller holds some deployment permission.
pub fn offers_dashboard(held: &HashSet<DeploymentPermission>) -> bool {
    !held.is_empty()
}

/// Whether the caller may open `tab`: each needs the deployment permission its content does.
pub fn may_open(held: &HashSet<DeploymentPermission>, tab: AdminTab) -> bool {
    use DeploymentPermission as P;
    let held = Held(held);
    let view = held.has(P::ViewDashboard);
    let directories = view
        || held.has(P::ModerateCommunities)
        || held.has(P::BanUsers)
        || held.has(P::ReviewReports)
        || held.has(P::RemoveContent);
    match tab {
        AdminTab::Overview | AdminTab::Moderation => view,
        AdminTab::Fleet => view || held.has(P::ManageVoiceServers),
        AdminTab::Invites => held.has(P::ManageRegistrationInvites),
        AdminTab::Roles => true,
        AdminTab::Reports => held.has(P::ReviewReports),
        AdminTab::ReportCategories => held.has(P::ManageReportCategories),
        AdminTab::Users | AdminTab::Communities => directories,
        AdminTab::Settings => held.has(P::ManageDeploymentSettings),
        AdminTab::Newsletter => held.has(P::SendNewsletters),
        AdminTab::Federation => held.has(P::ManageFederation),
        AdminTab::IdentityProviders => held.has(P::ManageIdentityProviders),
        AdminTab::Plugins => view || held.has(P::ManagePlugins),
        AdminTab::Transfers => held.has(P::ModerateCommunities),
        AdminTab::Jobs => held.has(P::ViewJobs),
    }
}

/// The tabs the caller may open, in the rail's order. Deployment roles shows to everyone, so a
/// caller offered the dashboard always has one.
pub fn allowed_tabs(held: &HashSet<DeploymentPermission>) -> Vec<AdminTab> {
    AdminTab::ALL
        .into_iter()
        .filter(|tab| may_open(held, *tab))
        .collect()
}

/// The tab shown when `asked` is opened: itself while the caller may open it, else the first
/// they may, as `/admin` and a tab they lost do.
pub fn tab_shown(
    held: &HashSet<DeploymentPermission>,
    asked: Option<AdminTab>,
) -> Option<AdminTab> {
    let allowed = allowed_tabs(held);
    asked
        .filter(|tab| allowed.contains(tab))
        .or_else(|| allowed.first().copied())
}

/// How far back the growth charts reach (`GrowthRange`), in the order their buttons stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrowthRange {
    ThreeMonths,
    SixMonths,
    OneYear,
    FiveYears,
    AllTime,
}

impl GrowthRange {
    pub const ALL: [GrowthRange; 5] = [
        GrowthRange::ThreeMonths,
        GrowthRange::SixMonths,
        GrowthRange::OneYear,
        GrowthRange::FiveYears,
        GrowthRange::AllTime,
    ];

    /// The name the deployment knows it by, in `?range=`.
    pub fn wire(self) -> &'static str {
        match self {
            GrowthRange::ThreeMonths => "threeMonths",
            GrowthRange::SixMonths => "sixMonths",
            GrowthRange::OneYear => "oneYear",
            GrowthRange::FiveYears => "fiveYears",
            GrowthRange::AllTime => "allTime",
        }
    }
}

/// How far back the database latency charts reach (`DatabaseLatencyRange`), in the order their
/// buttons stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LatencyRange {
    OneHour,
    OneDay,
    SevenDays,
}

impl LatencyRange {
    pub const ALL: [LatencyRange; 3] = [
        LatencyRange::OneHour,
        LatencyRange::OneDay,
        LatencyRange::SevenDays,
    ];

    /// The name the deployment knows it by, in `?range=`.
    pub fn wire(self) -> &'static str {
        match self {
            LatencyRange::OneHour => "oneHour",
            LatencyRange::OneDay => "oneDay",
            LatencyRange::SevenDays => "sevenDays",
        }
    }
}

/// The most the jobs preview counts to: the deployment stops counting there.
pub const JOBS_COUNTED: i64 = 1000;

/// A count of jobs as the preview's headings say it: past where the deployment stops counting,
/// the most it counted to and a plus (`999+`).
pub fn jobs_count_text(count: i64) -> String {
    if count >= JOBS_COUNTED {
        format!("{}+", crate::i18n::number(JOBS_COUNTED - 1))
    } else {
        crate::i18n::number(count)
    }
}

/// The share of its size past which the events stream is called nearly full.
pub const NEARLY_FULL: f64 = 0.9;

/// Whether a NATS stream holding `bytes` of `max_bytes` is nearly full.
pub fn nearly_full(bytes: i64, max_bytes: i64) -> bool {
    #[allow(clippy::cast_precision_loss)]
    let (bytes, max_bytes) = (bytes as f64, max_bytes as f64);
    bytes >= max_bytes * NEARLY_FULL
}

/// The largest count a deployment keeps, as `INTEGER` (`MAX_COUNT`).
pub const MAX_COUNT: i64 = 2_147_483_647;

/// A whole number typed into a count's field, from `least` to `most`: digits, with spaces and
/// commas between them as figures are grouped, the way a number field takes them. `None` for
/// anything else, a fraction among them.
pub fn parse_count(typed: &str, least: i64, most: i64) -> Option<i64> {
    let digits: String = typed
        .trim()
        .chars()
        .filter(|c| !(c.is_whitespace() || *c == ','))
        .collect();
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<i64>()
        .ok()
        .filter(|count| (least..=most).contains(count))
}

/// Where a registration invite stands (`InviteStatus`), the first of these that holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationInviteState {
    Revoked,
    UsedUp,
    Expired,
    Usable,
}

impl RegistrationInviteState {
    /// `invite`'s state at `now_ms`, on the deployment's clock as the read was answered, since
    /// its expiry is the deployment's.
    pub fn of(invite: &RegistrationInvite, now_ms: i64) -> RegistrationInviteState {
        if invite.revoked_at.is_some() {
            RegistrationInviteState::Revoked
        } else if invite.uses >= invite.max_uses {
            RegistrationInviteState::UsedUp
        } else if invite
            .expires_at
            .is_some_and(|ends| ends.timestamp_millis() <= now_ms)
        {
            RegistrationInviteState::Expired
        } else {
            RegistrationInviteState::Usable
        }
    }
}

/// How long a new registration invite lasts (`EXPIRIES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationExpiry {
    Never,
    Day,
    Week,
    Month,
}

impl RegistrationExpiry {
    pub const ALL: [RegistrationExpiry; 4] = [
        RegistrationExpiry::Never,
        RegistrationExpiry::Day,
        RegistrationExpiry::Week,
        RegistrationExpiry::Month,
    ];

    /// What the request asks for: `None` never ends.
    pub fn seconds(self) -> Option<i32> {
        const DAY: i32 = 86_400;
        match self {
            RegistrationExpiry::Never => None,
            RegistrationExpiry::Day => Some(DAY),
            RegistrationExpiry::Week => Some(7 * DAY),
            RegistrationExpiry::Month => Some(30 * DAY),
        }
    }
}

/// Who took a moderation log entry's action (`actorKindOf`): the deployment's `actorKind`; for a
/// deployment of a version without it, a named account is a person, and no account is an
/// operator for `purgeAttachment`, the one action such a deployment logged from the terminal,
/// and an account since gone otherwise. A kind this build does not know names its account,
/// where it has one, as a person's.
pub fn actor_kind_of(
    actor_kind: Option<ActorKind>,
    actor: Option<aspen_wire::UserId>,
    action: &str,
) -> ActorKind {
    match actor_kind {
        Some(ActorKind::Unrecognized) | None => {}
        Some(kind) => return kind,
    }
    if actor.is_some() {
        return ActorKind::User;
    }
    if action == "purgeAttachment" {
        ActorKind::Operator
    } else {
        ActorKind::DeletedAccount
    }
}

/// What the moderation log calls `action`, the name the server writes, or that name itself for
/// an action this build has no words for (a newer deployment's).
pub fn action_name(action: &str) -> String {
    match crate::i18n::key_at(&format!("admin.moderationActions.{action}")) {
        Some(key) => crate::i18n::format(key, &[]),
        None => action.to_owned(),
    }
}

/// A deployment permission's name and what it allows (`deploymentPermissionNames`). One a
/// newer deployment names is shown by its wire name, with nothing said of it.
pub fn deployment_permission_text(permission: DeploymentPermission) -> (String, String) {
    use crate::i18n::tr::deployment_permission_names as names;
    use DeploymentPermission as P;
    match permission {
        P::ViewDashboard => (names::view_dashboard::name(), names::view_dashboard::hint()),
        P::ManageRegistrationInvites => (
            names::manage_registration_invites::name(),
            names::manage_registration_invites::hint(),
        ),
        P::ManageVoiceServers => (
            names::manage_voice_servers::name(),
            names::manage_voice_servers::hint(),
        ),
        P::ManageDeploymentRoles => (
            names::manage_deployment_roles::name(),
            names::manage_deployment_roles::hint(),
        ),
        P::ModerateCommunities => (
            names::moderate_communities::name(),
            names::moderate_communities::hint(),
        ),
        P::ManageFederation => (
            names::manage_federation::name(),
            names::manage_federation::hint(),
        ),
        P::ReviewReports => (names::review_reports::name(), names::review_reports::hint()),
        P::RemoveContent => (names::remove_content::name(), names::remove_content::hint()),
        P::ManageReportCategories => (
            names::manage_report_categories::name(),
            names::manage_report_categories::hint(),
        ),
        P::BanUsers => (names::ban_users::name(), names::ban_users::hint()),
        P::MessageAnyUser => (
            names::message_any_user::name(),
            names::message_any_user::hint(),
        ),
        P::ManageDeploymentSettings => (
            names::manage_deployment_settings::name(),
            names::manage_deployment_settings::hint(),
        ),
        P::ManagePlugins => (names::manage_plugins::name(), names::manage_plugins::hint()),
        P::SendNewsletters => (
            names::send_newsletters::name(),
            names::send_newsletters::hint(),
        ),
        P::ViewJobs => (names::view_jobs::name(), names::view_jobs::hint()),
        P::ManageIdentityProviders => (
            names::manage_identity_providers::name(),
            names::manage_identity_providers::hint(),
        ),
        P::Unrecognized(name) => (name.as_str().to_owned(), String::new()),
    }
}

/// The caller's rank among the deployment's roles: their highest role's position, 0 with none.
pub fn rank_of(roles: &[DeploymentRole], mine: &[DeploymentRoleId]) -> i32 {
    roles
        .iter()
        .filter(|role| mine.contains(&role.id))
        .map(|role| role.position)
        .max()
        .unwrap_or(0)
        .max(0)
}

/// The chosen permission that includes `permission`, which a role then holds whether it is
/// chosen or not (`includedBy`); `None` when none does. The inclusions are the deployment's
/// (`AdminAccess::inclusions`), never a copy of its own.
pub fn included_by(
    permission: DeploymentPermission,
    chosen: &HashSet<DeploymentPermission>,
    inclusions: &[DeploymentPermissionInclusion],
) -> Option<DeploymentPermission> {
    inclusions
        .iter()
        .find(|inclusion| {
            chosen.contains(&inclusion.permission) && inclusion.includes.contains(&permission)
        })
        .map(|inclusion| inclusion.permission)
}

/// What the caller may do to someone's deployment roles in the users directory (`UserRoles`).
pub struct RoleGiving<'a> {
    pub roles: &'a [DeploymentRole],
    pub mine: &'a AdminAccess,
}

impl RoleGiving<'_> {
    fn rank(&self) -> i32 {
        rank_of(self.roles, &self.mine.roles)
    }

    fn manages(&self) -> bool {
        self.mine
            .permissions
            .contains(&DeploymentPermission::ManageDeploymentRoles)
    }

    /// Whether the caller may change the roles of someone holding `held`: holding Manage
    /// deployment roles, they change their own below their highest, and others' who rank below
    /// them.
    pub fn may_change(&self, held: &[DeploymentRoleId], themselves: bool) -> bool {
        let theirs = rank_of(self.roles, held);
        self.manages() && (themselves || theirs < self.rank())
    }

    /// Whether `role` may be given or taken from someone holding `held`: taking it needs rank
    /// alone, giving it holding every permission it grants.
    pub fn may_toggle(&self, role: &DeploymentRole, held: &[DeploymentRoleId]) -> bool {
        if role.position >= self.rank() {
            return false;
        }
        held.contains(&role.id)
            || role
                .permissions
                .iter()
                .all(|permission| self.mine.permissions.contains(permission))
    }
}

/// The page sizes a directory offers, the first its default (`PAGE_SIZES`).
pub const PAGE_SIZES: [i64; 4] = [15, 30, 50, 100];

/// How long typing pauses before a directory's search is sent, in milliseconds.
pub const SEARCH_DELAY_MS: u64 = 300;

/// The two orders a directory column sorts by, and which it tries first (names A to Z, dates
/// and counts largest first), as the server names them in `sort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnSort {
    pub ascending: &'static str,
    pub descending: &'static str,
    pub descending_first: bool,
}

/// Where a column stands in a directory's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortState {
    Ascending,
    Descending,
    None,
}

impl ColumnSort {
    /// A column sorted by `field`, `-field` descending.
    pub const fn by(
        ascending: &'static str,
        descending: &'static str,
        descending_first: bool,
    ) -> Self {
        ColumnSort {
            ascending,
            descending,
            descending_first,
        }
    }

    pub fn state(&self, sort: Option<&str>) -> SortState {
        match sort {
            Some(sort) if sort == self.ascending => SortState::Ascending,
            Some(sort) if sort == self.descending => SortState::Descending,
            Some(_) | None => SortState::None,
        }
    }

    /// The order pressing the column's heading chooses: its first while another sorts, then
    /// each way in turn.
    pub fn pressed(&self, sort: Option<&str>) -> &'static str {
        match self.state(sort) {
            SortState::None if self.descending_first => self.descending,
            SortState::None | SortState::Descending => self.ascending,
            SortState::Ascending => self.descending,
        }
    }
}

/// The users directory's sortable columns, and its order when none is chosen.
pub const USERS_BY_NAME: ColumnSort = ColumnSort::by("name", "-name", false);
pub const USERS_BY_JOINED: ColumnSort = ColumnSort::by("createdAt", "-createdAt", true);
pub const COMMUNITIES_BY_NAME: ColumnSort = ColumnSort::by("name", "-name", false);
pub const COMMUNITIES_BY_MEMBERS: ColumnSort = ColumnSort::by("members", "-members", true);
pub const COMMUNITIES_BY_CREATED: ColumnSort = ColumnSort::by("createdAt", "-createdAt", true);
pub const NEWEST_FIRST: &str = "-createdAt";

/// A page of a directory read by offset: the rows it shows, and whether another follows, known
/// by asking for one row more than it shows, never by how many came.
#[derive(Debug, Clone, PartialEq)]
pub struct OffsetPage<T> {
    pub rows: Vec<T>,
    pub more: bool,
}

impl<T> OffsetPage<T> {
    /// The page of `size` from what a read asking for `size + 1` answered.
    pub fn of(mut found: Vec<T>, size: i64) -> Self {
        let size = usize::try_from(size).unwrap_or(0);
        let more = found.len() > size;
        found.truncate(size);
        OffsetPage { rows: found, more }
    }
}

/// The linked accounts the server counts for an identity provider, past which it shows
/// "1000+": it counts one more, so as to know (`LINKED_COUNTED`).
pub const LINKED_COUNTED: i64 = 1000;

/// How many report cases a page lists (`PAGE` in `Reports.tsx`).
pub const REPORT_PAGE: i64 = 15;

/// Where the deployment stops counting cases (`MAX_COUNTED_CASES`).
const MAX_COUNTED_CASES: i64 = 1000;

/// A count of cases as shown: "999+" from where the deployment stops counting.
pub fn case_count_text(count: i64) -> String {
    if count >= MAX_COUNTED_CASES {
        "999+".to_owned()
    } else {
        count.to_string()
    }
}

/// Two pages of cases as one, the later's after the earlier's, continuing where it does
/// (`reportPages.ts`).
pub fn joined_cases(earlier: ReportCaseList, later: ReportCaseList) -> ReportCaseList {
    let ReportCaseList {
        attachments,
        cases,
        categories,
        channels,
        communities,
        messages,
        next_cursor,
        users,
    } = later;
    let mut list = earlier;
    list.attachments.extend(attachments);
    list.cases.extend(cases);
    list.categories.extend(categories);
    list.channels.extend(channels);
    list.communities.extend(communities);
    list.messages.extend(messages);
    list.users.extend(users);
    list.next_cursor = next_cursor;
    list
}

/// `order` with `id` moved `by` places (-1 up, 1 down), or `None` when it is not there or would
/// leave the list: the deployment's own report categories, put in order.
pub fn moved<T: PartialEq + Copy>(order: &[T], id: T, by: isize) -> Option<Vec<T>> {
    let at = order.iter().position(|each| *each == id)?;
    let to = at.checked_add_signed(by).filter(|to| *to < order.len())?;
    let mut order = order.to_vec();
    order.swap(at, to);
    Some(order)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_count_is_whole_digits_within_its_bounds() {
        use super::parse_count;
        assert_eq!(parse_count(" 1,000 ", 0, 5000), Some(1000));
        assert_eq!(parse_count("12 345", 0, 99_999), Some(12_345));
        assert_eq!(parse_count("0", 1, 10), None);
        assert_eq!(parse_count("1.5", 0, 10), None);
        assert_eq!(parse_count("-3", -10, 10), None);
        assert_eq!(parse_count("", 0, 10), None);
        assert_eq!(parse_count("99999999999", 0, super::MAX_COUNT), None);
    }

    /// Each state is judged past its threshold, and a revoked invite reads as revoked whatever
    /// else holds of it.
    #[test]
    fn a_registration_invite_stands_as_its_first_state_that_holds() {
        use super::{RegistrationInviteState as S, *};
        let at = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap();
        let invite = |uses: i32, expires: Option<i64>, revoked: bool| -> RegistrationInvite {
            serde_json::from_value(serde_json::json!({
                "code": "abc", "community": null, "createdAt": at(0), "createdBy": null,
                "expiresAt": expires.map(at), "maxUses": 2, "note": null,
                "revokedAt": revoked.then(|| at(5)), "usable": true, "uses": uses,
            }))
            .unwrap()
        };
        assert_eq!(S::of(&invite(1, None, false), 1_000), S::Usable);
        assert_eq!(S::of(&invite(1, Some(1_000), false), 999), S::Usable);
        assert_eq!(S::of(&invite(1, Some(1_000), false), 1_000), S::Expired);
        assert_eq!(S::of(&invite(2, Some(1_000), false), 2_000), S::UsedUp);
        assert_eq!(S::of(&invite(3, None, false), 0), S::UsedUp);
        assert_eq!(S::of(&invite(2, Some(1_000), true), 2_000), S::Revoked);
    }

    use super::*;
    use DeploymentPermission as P;

    fn held(permissions: &[P]) -> HashSet<P> {
        permissions.iter().copied().collect()
    }

    #[test]
    fn deployment_roles_show_to_everyone_and_the_rest_by_permission() {
        assert_eq!(allowed_tabs(&held(&[])), vec![AdminTab::Roles]);
        assert_eq!(
            allowed_tabs(&held(&[P::ReviewReports])),
            vec![
                AdminTab::Roles,
                AdminTab::Reports,
                AdminTab::Users,
                AdminTab::Communities
            ]
        );
        assert_eq!(
            allowed_tabs(&held(&[P::ViewDashboard])),
            vec![
                AdminTab::Overview,
                AdminTab::Fleet,
                AdminTab::Roles,
                AdminTab::Users,
                AdminTab::Communities,
                AdminTab::Plugins,
                AdminTab::Moderation
            ]
        );
        assert_eq!(
            allowed_tabs(&held(&[P::ModerateCommunities, P::ManagePlugins])),
            vec![
                AdminTab::Roles,
                AdminTab::Users,
                AdminTab::Communities,
                AdminTab::Plugins,
                AdminTab::Transfers
            ]
        );
        let every: HashSet<P> = P::ALL.iter().copied().collect();
        assert_eq!(allowed_tabs(&every), AdminTab::ALL.to_vec());
    }

    #[test]
    fn a_tab_not_open_to_the_caller_gives_way_to_the_first() {
        let reviewer = held(&[P::ReviewReports]);
        assert_eq!(tab_shown(&reviewer, None), Some(AdminTab::Roles));
        assert_eq!(
            tab_shown(&reviewer, Some(AdminTab::Overview)),
            Some(AdminTab::Roles)
        );
        assert_eq!(
            tab_shown(&reviewer, Some(AdminTab::Reports)),
            Some(AdminTab::Reports)
        );
    }

    #[test]
    fn every_tab_has_its_own_segment() {
        for tab in AdminTab::ALL {
            assert_eq!(AdminTab::of_segment(tab.segment()), Some(tab));
        }
        assert_eq!(AdminTab::of_segment("nowhere"), None);
    }

    // As `moderationActor.test.ts`.
    #[test]
    fn the_actor_is_the_deployments_word_else_read_from_the_entry() {
        let someone = Some(aspen_wire::UserId(uuid::Uuid::from_u128(7)));
        assert_eq!(
            actor_kind_of(Some(ActorKind::Operator), someone, "banUser"),
            ActorKind::Operator
        );
        assert_eq!(
            actor_kind_of(Some(ActorKind::DeletedAccount), None, "purgeAttachment"),
            ActorKind::DeletedAccount
        );
        assert_eq!(actor_kind_of(None, someone, "banUser"), ActorKind::User);
        assert_eq!(
            actor_kind_of(None, None, "purgeAttachment"),
            ActorKind::Operator
        );
        assert_eq!(
            actor_kind_of(None, None, "deleteMessage"),
            ActorKind::DeletedAccount
        );
        assert_eq!(
            actor_kind_of(Some(ActorKind::Unrecognized), someone, "x"),
            ActorKind::User
        );
    }

    fn role(id: u128, position: i32, permissions: &[P]) -> DeploymentRole {
        DeploymentRole {
            id: DeploymentRoleId(uuid::Uuid::from_u128(id)),
            position,
            name: format!("role {id}"),
            permissions: permissions.to_vec(),
            hue: None,
        }
    }

    #[test]
    fn rank_is_the_highest_role_held() {
        let roles = [role(1, 1, &[]), role(2, 2, &[]), role(3, 3, &[])];
        assert_eq!(rank_of(&roles, &[]), 0);
        assert_eq!(rank_of(&roles, &[roles[0].id, roles[1].id]), 2);
        assert_eq!(rank_of(&roles, &[roles[2].id]), 3);
    }

    #[test]
    fn giving_a_role_takes_rank_and_every_permission_it_grants() {
        let roles = [
            role(1, 1, &[P::ReviewReports]),
            role(2, 2, &[P::BanUsers]),
            role(3, 3, &[P::ManageDeploymentRoles, P::ReviewReports]),
        ];
        let mine = AdminAccess {
            inclusions: Vec::new(),
            permissions: vec![P::ManageDeploymentRoles, P::ReviewReports],
            roles: vec![roles[2].id],
        };
        let giving = RoleGiving {
            roles: &roles,
            mine: &mine,
        };
        assert!(giving.may_change(&[roles[0].id], false));
        assert!(!giving.may_change(&[roles[2].id], false));
        assert!(giving.may_change(&[roles[2].id], true));
        assert!(giving.may_toggle(&roles[0], &[]));
        // Ban users is not the caller's to give, but taking it needs rank alone.
        assert!(!giving.may_toggle(&roles[1], &[]));
        assert!(giving.may_toggle(&roles[1], &[roles[1].id]));
        assert!(!giving.may_toggle(&roles[2], &[]));
    }

    #[test]
    fn a_chosen_permission_names_what_it_includes() {
        let inclusions = [DeploymentPermissionInclusion {
            permission: P::ModerateCommunities,
            includes: vec![P::ReviewReports, P::RemoveContent],
        }];
        let chosen = held(&[P::ModerateCommunities]);
        assert_eq!(
            included_by(P::ReviewReports, &chosen, &inclusions),
            Some(P::ModerateCommunities)
        );
        assert_eq!(included_by(P::BanUsers, &chosen, &inclusions), None);
        assert_eq!(included_by(P::ReviewReports, &held(&[]), &inclusions), None);
    }

    #[test]
    fn a_heading_sorts_its_first_way_then_each_in_turn() {
        assert_eq!(USERS_BY_NAME.pressed(Some(NEWEST_FIRST)), "name");
        assert_eq!(USERS_BY_NAME.pressed(Some("name")), "-name");
        assert_eq!(USERS_BY_NAME.pressed(Some("-name")), "name");
        assert_eq!(USERS_BY_JOINED.pressed(Some("name")), "-createdAt");
        assert_eq!(USERS_BY_JOINED.pressed(Some("-createdAt")), "createdAt");
        assert_eq!(
            USERS_BY_JOINED.state(Some(NEWEST_FIRST)),
            SortState::Descending
        );
        assert_eq!(USERS_BY_NAME.state(None), SortState::None);
    }

    #[test]
    fn a_page_knows_another_follows_by_the_row_past_it() {
        let page = OffsetPage::of((0..16).collect(), 15);
        assert_eq!(page.rows.len(), 15);
        assert!(page.more);
        let last = OffsetPage::of((0..15).collect(), 15);
        assert!(!last.more);
        let empty = OffsetPage::<i32>::of(Vec::new(), 15);
        assert!(!empty.more && empty.rows.is_empty());
    }

    #[test]
    fn every_action_the_log_records_has_words() {
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../../spec/moderation_actions.json")).unwrap();
        let actions = spec["actions"].as_array().unwrap();
        assert!(!actions.is_empty());
        for action in actions {
            let action = action.as_str().unwrap();
            let path = format!("admin.moderationActions.{action}");
            assert!(
                crate::i18n::key_at(&path).is_some(),
                "{action} has no words"
            );
        }
        assert_eq!(action_name("someNewerAction"), "someNewerAction");
    }

    #[test]
    fn a_case_count_stops_where_the_deployment_stops_counting() {
        assert_eq!(case_count_text(0), "0");
        assert_eq!(case_count_text(999), "999");
        assert_eq!(case_count_text(1000), "999+");
        assert_eq!(case_count_text(5000), "999+");
    }

    #[test]
    fn pages_of_cases_join_in_order_and_continue_where_the_later_does() {
        let page = |cases: &[&str], next: Option<&str>| -> ReportCaseList {
            serde_json::from_value(serde_json::json!({
                "attachments": [], "categories": [], "channels": [], "communities": [],
                "messages": [], "users": [],
                "cases": cases.iter().map(|id| case(id)).collect::<Vec<_>>(),
                "nextCursor": next,
            }))
            .unwrap()
        };
        let joined = joined_cases(page(&[ID_A], Some("b")), page(&[ID_B], None));
        let ids: Vec<String> = joined
            .cases
            .iter()
            .map(|case| case.id.0.to_string())
            .collect();
        assert_eq!(ids, [ID_A, ID_B]);
        assert_eq!(joined.next_cursor, None);
        let more = joined_cases(page(&[ID_A], None), page(&[ID_B], Some("c")));
        assert_eq!(more.next_cursor.as_deref(), Some("c"));
    }

    const ID_A: &str = "01900000-0000-7000-8000-00000000000a";
    const ID_B: &str = "01900000-0000-7000-8000-00000000000b";

    fn case(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "kind": "message", "subject": ID_A, "status": "open",
            "openedAt": "2026-12-01T00:00:00Z", "lastReportedAt": "2026-12-01T00:00:00Z",
            "reportCount": 1, "reports": [], "mayAct": true, "subjectBanned": false,
            "closedAt": null, "closedBy": null, "community": null, "message": null,
            "resolution": null,
        })
    }

    #[test]
    fn a_category_moves_within_the_list_and_no_further() {
        assert_eq!(moved(&[1, 2, 3], 2, -1), Some(vec![2, 1, 3]));
        assert_eq!(moved(&[1, 2, 3], 2, 1), Some(vec![1, 3, 2]));
        assert_eq!(moved(&[1, 2, 3], 1, -1), None);
        assert_eq!(moved(&[1, 2, 3], 3, 1), None);
        assert_eq!(moved(&[1, 2, 3], 4, 1), None);
    }
}
