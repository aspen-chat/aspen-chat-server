//! The API server's HTTP front end (the `api` layer): the REST handlers and their OpenAPI
//! document, the event stream, rate limits by route, and the web client and pages each server
//! serves. What each request does is `aspen_app`'s.

use crate::error::{ApiError, ProblemCode};
use aspen_app as app;
use aspen_app::aspen_config::AspenConfig;
use aspen_app::context::{GlobalServerContext, Role};
// The catalogue `t!` reads, which `aspen_locale` holds.
use aspen_locale::{_rust_i18n_try_translate, t};
pub use aspen_wire::API_PREFIX;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION, RETRY_AFTER};
use axum::routing::any;
use tower_http::cors::{AllowOrigin, CorsLayer};

pub mod activity;
pub mod admin;
pub mod asset_links;
pub mod attachment;
pub mod auth;
pub mod ban;
pub mod block;
pub mod bot;
pub mod bot_command;
pub mod bulk_ban;
pub mod category;
pub mod category_collapse;
pub mod category_mute;
pub mod channel;
pub mod channel_mute;
pub mod community;
pub mod custom_emoji;
pub mod deadline;
pub mod deployment;
pub mod deployment_document;
pub mod deployment_settings;
pub mod device_credential;
pub mod device_link;
pub mod disconnect;
pub mod dm;
pub mod email;
pub mod error;
pub mod event_stream;
pub mod extract;
pub mod federation;
pub mod hand_written;
pub mod health;
pub mod icon;
pub mod include;
pub mod invite;
pub mod jobs;
pub mod link_preview;
pub mod message;
pub mod meta;
pub use aspen_wire::message_enum;
pub mod identity_provider;
pub mod media;
pub mod metrics;
pub mod notification_setting;
pub mod passkey_page;
pub mod plugin;
pub mod poll;
pub mod presence_override;
pub mod push;
pub mod rate_limit;
pub mod react;
pub mod read_state;
pub mod report;
pub mod role;
pub mod saved_message;
pub mod scheduled_message;
mod schema;
pub mod security;
pub mod thread_follow;
pub mod user;
pub mod voice;
pub mod web_client;

use std::sync::Arc;
use std::time::Duration;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, openapi};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub const TAG_AUTH: &str = "auth";
pub const TAG_USERS: &str = "users";
pub const TAG_COMMUNITIES: &str = "communities";
pub const TAG_CATEGORIES: &str = "categories";
pub const TAG_CHANNELS: &str = "channels";
pub const TAG_MESSAGES: &str = "messages";
pub const TAG_REACTIONS: &str = "reactions";
pub const TAG_POLLS: &str = "polls";
pub const TAG_VOICE: &str = "voice";
pub const TAG_INVITES: &str = "invites";
pub const TAG_ATTACHMENTS: &str = "attachments";
pub const TAG_ICONS: &str = "icons";
pub const TAG_DMS: &str = "dms";
pub const TAG_SECURITY: &str = "security";
pub const TAG_ADMIN: &str = "administration";
pub const TAG_DEPLOYMENT: &str = "deployment";
pub const TAG_ROLES: &str = "roles";
pub const TAG_CUSTOM_EMOJI: &str = "custom emoji";
pub const TAG_BANS: &str = "bans";
pub const TAG_REPORTS: &str = "reports";
pub const TAG_PLUGINS: &str = "plugins";
pub const TAG_META: &str = "meta";

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Aspen",
        description = "REST API of the Aspen chat server. Every response body is JSON; every \
            error is an RFC 9457 Problem Details document (`application/problem+json`) whose \
            `code` field is the stable discriminator clients branch on. Updates use JSON Merge \
            Patch semantics: omitted fields are unchanged, `null` clears a nullable field. \
            Reads that accept `include` return `{data, included}`, with the requested related \
            records under `included` keyed by record type; writes that accept it return the \
            record with `included` beside its fields. \
            Real-time changes are delivered over the WebSocket at `/api/v1/events`; the event \
            payloads are described by the companion `event_schema.json`, which the server \
            serves at `/api/v1/meta/event_schema.json` beside this document."
    ),
    modifiers(&SecurityAddon),
    // Enums that appear only inside query parameters are not collected from handlers the way
    // body types are, so they are registered here to keep them named components.
    components(schemas(
        community::CommunityInclude,
        community::JoinInclude,
        activity::ActivityView,
        message::MessageInclude,
        message::MessageHolding,
        dm::DmInclude,
        block::BlockInclude,
        bulk_ban::BulkBanInclude,
        channel::ManaSenderInclude,
        poll::PollInclude,
        poll::PollOption,
        poll::PollVote,
        scheduled_message::ScheduledMessageInclude,
        invite::InviteInclude,
        invite::RegistrationInviteInclude,
        device_link::DeviceLinkStatus
    )),
    tags(
        (name = TAG_AUTH, description = "Signing in (password, second factor, passkey, or from another device by a QR code), re-verifying, signing out, and session refresh"),
        (name = TAG_USERS, description = "Accounts. `@me` addresses the calling user."),
        (name = TAG_SECURITY, description = "A user's second factors: authenticator app, passkeys, and recovery codes"),
        (name = TAG_COMMUNITIES, description = "Communities and their membership"),
        (name = TAG_ROLES, description = "Roles and permissions in a community: roles, who holds them, channel and category overrides, removing members, and ownership"),
        (name = TAG_CUSTOM_EMOJI, description = "A community's own emoji: listing, adding, renaming, and removing them"),
        (name = TAG_BANS, description = "Bans from a community: listing, banning, lifting, and banning many at once"),
        (name = TAG_REPORTS, description = "Reports of messages and profiles to the deployment's moderators, their review, and the categories they are made in"),
        (name = TAG_CATEGORIES, description = "Groupings of channels inside a community"),
        (name = TAG_CHANNELS, description = "Text and voice channels, threads, and DMs"),
        (name = TAG_MESSAGES, description = "Messages within a channel, and the threads they start"),
        (name = TAG_DMS, description = "Direct messages: DMs between two people and group DMs, outside any community"),
        (name = TAG_REACTIONS, description = "Emoji reactions on messages"),
        (name = TAG_POLLS, description = "Timed polls posted to a channel, and votes on them"),
        (name = TAG_VOICE, description = "Voice calls: joining a channel's call, the voice server registry, and failure reports"),
        (name = TAG_INVITES, description = "Invite codes for joining communities"),
        (name = TAG_ATTACHMENTS, description = "Files attached to messages (two-phase direct-to-storage upload)"),
        (name = TAG_ICONS, description = "User and community icons (two-phase direct-to-storage upload)"),
        (name = TAG_DEPLOYMENT, description = "How the deployment presents itself: its display name and icon. And whether the server answering is up, and reaches what it needs"),
        (name = TAG_META, description = "What the deployment's server says of itself: the version and commit it was built from, and the documents describing its API, event stream, federation, voice signalling, and the mobile apps' call bridge, listed by `file_index.json`"),
        (name = TAG_PLUGINS, description = "The deployment's plugins: their catalogue, communities turning them on and configuring them, what they say about people, and the dashboard's view of them. Each plugin's own routes, `/plugins/{plugin}/routes/{*path}`, are the plugin's and not described here."),
    )
)]
struct ApiDoc;

struct SecurityAddon;
impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut openapi::OpenApi) {
        openapi
            .components
            .get_or_insert(Default::default())
            .security_schemes
            .insert(
                "bearerAuth".to_string(),
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("opaque")
                        .description(Some(
                            "Session token from `POST /auth/login` or `POST /auth/token-refresh`.",
                        ))
                        .build(),
                ),
            );
    }
}

/// The CORS layer, which lets a page of any origin call the API. The web client is served at
/// the API's own origin, but the desktop app's pages (`file:`), the mobile apps' (an app-local
/// origin), and other deployments' web clients, whose users this deployment may admit, are each
/// elsewhere. Every request is authenticated by a bearer token rather than a cookie, so no
/// origin gains anything a page could not already do with the token it holds.
fn cors_layer() -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::any())
        .allow_methods(rate_limit::API_METHODS)
        .allow_headers([
            AUTHORIZATION,
            CONTENT_TYPE,
            device_credential::DEVICE_HEADER,
        ])
        .expose_headers([LOCATION, RETRY_AFTER, device_credential::RENEWAL_HEADER])
        .max_age(Duration::from_secs(60 * 60))
}

/// Every API route, relative to `API_PREFIX`.
fn api_routes() -> OpenApiRouter<GlobalServerContext> {
    OpenApiRouter::new()
        .routes(routes!(auth::login))
        .routes(routes!(auth::login_second_factor))
        .routes(routes!(auth::auth_methods))
        .routes(routes!(health::health))
        .routes(routes!(health::ready))
        .routes(routes!(meta::openapi_yaml))
        .routes(routes!(meta::event_schema))
        .routes(routes!(meta::federation_schema))
        .routes(routes!(meta::voice_signal_schema))
        .routes(routes!(meta::call_bridge_schema))
        .routes(routes!(meta::version))
        .routes(routes!(meta::file_index))
        .routes(routes!(
            deployment_settings::get_deployment_profile,
            deployment_settings::update_deployment_profile
        ))
        .routes(routes!(
            deployment_document::get_document,
            deployment_document::publish_document,
            deployment_document::withdraw_document
        ))
        .routes(routes!(
            deployment_settings::get_settings,
            deployment_settings::update_settings
        ))
        .routes(routes!(auth::reauthenticate))
        .routes(routes!(auth::start_passkey_ceremony))
        .routes(routes!(auth::get_passkey_ceremony))
        .routes(routes!(auth::complete_passkey_ceremony))
        .routes(routes!(auth::claim_passkey_ceremony))
        .routes(routes!(identity_provider::start_flow))
        .routes(routes!(identity_provider::claim_flow))
        .routes(routes!(identity_provider::create_account))
        .routes(routes!(identity_provider::unlink_identity))
        .routes(routes!(
            identity_provider::list_providers,
            identity_provider::create_provider
        ))
        .routes(routes!(
            identity_provider::update_provider,
            identity_provider::remove_provider
        ))
        .routes(routes!(device_link::start_device_link))
        .routes(routes!(
            device_link::get_device_link,
            device_link::cancel_device_link
        ))
        .routes(routes!(device_link::scan_device_link))
        .routes(routes!(device_link::approve_device_link))
        .routes(routes!(device_link::claim_device_link))
        .routes(routes!(device_link::enter_device_link_code))
        .routes(routes!(auth::logout))
        .routes(routes!(auth::token_refresh))
        .routes(routes!(device_credential::challenge))
        .routes(routes!(device_credential::redeem))
        .routes(routes!(user::create_user, user::read_users))
        .routes(routes!(
            user::get_user,
            user::update_user,
            user::delete_user
        ))
        .routes(routes!(user::get_preferences, user::update_preferences))
        .routes(routes!(user::get_statuses))
        .routes(routes!(
            presence_override::read_presence_override,
            presence_override::put_presence_override,
            presence_override::delete_presence_override
        ))
        .routes(routes!(user::list_user_communities))
        .routes(routes!(user::change_password))
        .routes(routes!(security::get_security))
        .routes(routes!(security::begin_totp, security::remove_totp))
        .routes(routes!(security::confirm_totp))
        .routes(routes!(security::rename_passkey, security::remove_passkey))
        .routes(routes!(security::regenerate_recovery_codes))
        .routes(routes!(security::end_other_sign_ins))
        .routes(routes!(community::create_community))
        .routes(routes!(
            community::get_community,
            community::update_community,
            community::delete_community
        ))
        .routes(routes!(community::list_community_members))
        .routes(routes!(
            community::join_community,
            community::update_membership,
            community::leave_community
        ))
        .routes(routes!(community::list_community_channels))
        .routes(routes!(role::list_roles, role::create_role))
        .routes(routes!(ban::read_community_bans))
        .routes(routes!(
            ban::read_community_ban,
            ban::ban_community_member,
            ban::lift_community_ban
        ))
        .routes(routes!(bulk_ban::read_community_bulk_ban_candidates))
        .routes(routes!(bulk_ban::bulk_ban_community_members))
        .routes(routes!(bulk_ban::read_bulk_ban))
        .routes(routes!(
            custom_emoji::read_emoji,
            custom_emoji::create_emoji
        ))
        .routes(routes!(
            custom_emoji::update_emoji,
            custom_emoji::delete_emoji
        ))
        .routes(routes!(role::update_role, role::delete_role))
        .routes(routes!(role::reorder_roles))
        .routes(routes!(role::add_member_role, role::remove_member_role))
        .routes(routes!(
            community::get_community_member,
            role::remove_member,
            bot::add_bot
        ))
        .routes(routes!(community::clear_nickname))
        .routes(routes!(role::transfer_ownership))
        .routes(routes!(
            role::set_channel_override,
            role::clear_channel_override
        ))
        .routes(routes!(
            role::set_category_override,
            role::clear_category_override
        ))
        .routes(routes!(
            category::create_category,
            category::list_community_categories
        ))
        .routes(routes!(
            invite::create_invite,
            invite::list_community_invites
        ))
        .routes(routes!(
            invite::get_invite,
            invite::update_invite,
            invite::revoke_invite
        ))
        .routes(routes!(invite::get_registration_invite))
        .routes(routes!(
            category::get_category,
            category::update_category,
            category::delete_category
        ))
        .routes(routes!(category::list_category_channels))
        .routes(routes!(channel::create_channel))
        .routes(routes!(
            channel::get_channel,
            channel::update_channel,
            channel::delete_channel
        ))
        .routes(routes!(channel::list_channel_pins))
        .routes(routes!(channel::get_channel_presence))
        .routes(routes!(channel::list_mana_senders))
        .routes(routes!(
            message::create_message,
            message::list_channel_messages
        ))
        .routes(routes!(
            message::get_message,
            message::update_message,
            message::delete_message
        ))
        .routes(routes!(message::search_messages))
        .routes(routes!(message::list_held_messages))
        .routes(routes!(message::cancel_held_message))
        .routes(routes!(scheduled_message::schedule_message))
        .routes(routes!(scheduled_message::list_scheduled_messages))
        .routes(routes!(
            scheduled_message::get_scheduled_message,
            scheduled_message::update_scheduled_message,
            scheduled_message::delete_scheduled_message
        ))
        .routes(routes!(scheduled_message::send_scheduled_message))
        .routes(routes!(push::create_push_subscription))
        .routes(routes!(push::delete_push_subscription))
        .routes(routes!(message::open_thread))
        .routes(routes!(message::reply_in_thread))
        .routes(routes!(message::echo_reply))
        .routes(routes!(message::pin_message, message::unpin_message))
        .routes(routes!(
            message::remove_attachment,
            message::update_message_attachment
        ))
        .routes(routes!(email::get_email, email::update_email))
        .routes(routes!(
            email::set_email_address,
            email::remove_email_address
        ))
        .routes(routes!(email::resend_email_verification))
        .routes(routes!(email::verify_email))
        .routes(routes!(email::start_password_reset))
        .routes(routes!(email::send_password_reset_code))
        .routes(routes!(email::complete_password_reset))
        .routes(routes!(
            email::list_newsletter_posts,
            email::create_newsletter_post
        ))
        .routes(routes!(
            email::get_newsletter_post,
            email::update_newsletter_post,
            email::delete_newsletter_post
        ))
        .routes(routes!(email::test_newsletter_post))
        .routes(routes!(email::send_newsletter_post))
        .routes(routes!(dm::open_dm, dm::list_dms))
        .routes(routes!(dm::add_recipient))
        .routes(routes!(dm::leave_dm))
        .routes(routes!(react::add_reaction, react::remove_reaction))
        .routes(routes!(react::list_reactors))
        .routes(routes!(react::remove_users_reaction))
        .routes(routes!(react::list_frequent_emoji))
        .routes(routes!(admin::get_admin_access))
        .routes(routes!(admin::get_overview))
        .routes(routes!(admin::list_users))
        .routes(routes!(admin::list_communities))
        .routes(routes!(admin::get_community_reach))
        .routes(routes!(admin::take_down_community))
        .routes(routes!(bulk_ban::read_deployment_bulk_ban_candidates))
        .routes(routes!(bulk_ban::bulk_ban_from_deployment))
        .routes(routes!(
            admin::list_registration_invites,
            admin::create_registration_invite
        ))
        .routes(routes!(admin::revoke_registration_invite))
        .routes(routes!(admin::get_fleet))
        .routes(routes!(admin::get_database_latency))
        .routes(routes!(admin::get_growth))
        .routes(routes!(
            admin::read_user_ban,
            admin::ban_user,
            admin::lift_ban
        ))
        .routes(routes!(report::list_report_categories))
        .routes(routes!(report::report_message))
        .routes(routes!(report::report_profile))
        .routes(routes!(report::report_nickname))
        .routes(routes!(report::list_report_cases))
        .routes(routes!(report::get_report_counts))
        .routes(routes!(report::get_report_case))
        .routes(routes!(report::get_report_context))
        .routes(routes!(report::resolve_report_case))
        .routes(routes!(
            report::dismiss_report_case,
            report::restore_report_case
        ))
        .routes(routes!(
            report::list_all_report_categories,
            report::create_report_category
        ))
        .routes(routes!(report::update_report_category))
        .routes(routes!(report::order_report_categories))
        .routes(routes!(federation::issue_assertion))
        .routes(routes!(federation::federated_sign_in))
        .routes(routes!(federation::list_foreign_deployments))
        .routes(routes!(federation::forget_foreign_deployment))
        .routes(routes!(federation::home_avatar))
        .routes(routes!(federation::receive_notice))
        .routes(routes!(federation::answer_standing))
        .routes(routes!(
            federation::get_federation,
            federation::update_federation
        ))
        .routes(routes!(
            federation::list_deployments,
            federation::add_deployment
        ))
        .routes(routes!(
            federation::get_deployment,
            federation::update_deployment,
            federation::remove_deployment
        ))
        .routes(routes!(federation::contact_deployment))
        .routes(routes!(federation::accept_key))
        .routes(routes!(
            federation::add_to_list,
            federation::remove_from_list
        ))
        .routes(routes!(
            deployment::list_deployment_roles,
            deployment::create_deployment_role
        ))
        .routes(routes!(
            deployment::update_deployment_role,
            deployment::delete_deployment_role
        ))
        .routes(routes!(deployment::reorder_deployment_roles))
        .routes(routes!(
            deployment::add_user_deployment_role,
            deployment::remove_user_deployment_role
        ))
        .routes(routes!(deployment::read_moderation_log))
        .routes(routes!(jobs::read_jobs))
        .routes(routes!(deployment::read_file_transfer_log))
        .routes(routes!(deployment::list_user_dms))
        .routes(routes!(poll::create_poll))
        .routes(routes!(poll::get_poll))
        .routes(routes!(poll::close_poll))
        .routes(routes!(poll::add_vote, poll::remove_vote))
        .routes(routes!(poll::list_voters))
        .routes(routes!(poll::add_write_in))
        .routes(routes!(poll::remove_write_in))
        .routes(routes!(
            read_state::get_read_state,
            read_state::put_read_state
        ))
        .routes(routes!(read_state::put_read_states))
        .routes(routes!(
            channel_mute::mute_channel,
            channel_mute::unmute_channel
        ))
        .routes(routes!(
            thread_follow::follow_thread,
            thread_follow::unfollow_thread
        ))
        .routes(routes!(thread_follow::read_follows))
        .routes(routes!(saved_message::read_saves))
        .routes(routes!(saved_message::read_saved_messages))
        .routes(routes!(
            saved_message::save_message,
            saved_message::unsave_message
        ))
        .routes(routes!(activity::read_activity))
        .routes(routes!(
            notification_setting::set_community_notifications,
            notification_setting::reset_community_notifications
        ))
        .routes(routes!(
            notification_setting::set_channel_notifications,
            notification_setting::reset_channel_notifications
        ))
        .routes(routes!(
            notification_setting::set_category_notifications,
            notification_setting::reset_category_notifications
        ))
        .routes(routes!(
            category_mute::mute_category,
            category_mute::unmute_category
        ))
        .routes(routes!(block::list_blocks))
        .routes(routes!(bot::list_bots, bot::create_bot))
        .routes(routes!(bot::rotate_bot_token))
        .routes(routes!(bot::offer_bot_transfer, bot::end_bot_transfer))
        .routes(routes!(bot::accept_bot_transfer))
        .routes(routes!(bot::list_bot_transfers))
        .routes(routes!(bot::update_bot, bot::delete_bot))
        .routes(routes!(
            bot_command::publish_bot_commands,
            bot_command::read_bot_commands
        ))
        .routes(routes!(
            bot_command::channel_commands,
            bot_command::invoke_command
        ))
        .routes(routes!(block::block_user, block::unblock_user))
        .routes(routes!(
            category_collapse::collapse_category,
            category_collapse::expand_category
        ))
        .routes(routes!(
            category_collapse::collapse_all_categories,
            category_collapse::expand_all_categories
        ))
        .routes(routes!(voice::join_voice))
        .routes(routes!(voice::get_channel_voice))
        .routes(routes!(voice::decline_call))
        .routes(routes!(
            voice::moderate_voice_participant,
            voice::kick_voice_participant
        ))
        .routes(routes!(
            voice::list_voice_servers,
            voice::create_voice_server
        ))
        .routes(routes!(
            voice::update_voice_server,
            voice::delete_voice_server
        ))
        .routes(routes!(voice::report_voice_server_failure))
        .routes(routes!(voice::read_voice_mutes))
        .routes(routes!(
            voice::read_voice_mute,
            voice::put_voice_mute,
            voice::delete_voice_mute
        ))
        .routes(routes!(attachment::init_attachment_upload))
        .routes(routes!(attachment::confirm_attachment_upload))
        .routes(routes!(attachment::renew_attachment_upload))
        .routes(routes!(
            attachment::get_attachment,
            attachment::update_attachment,
            attachment::delete_attachment
        ))
        .routes(routes!(icon::init_icon_upload))
        .routes(routes!(icon::confirm_icon_upload))
        .routes(routes!(icon::get_icon, icon::delete_icon))
        .routes(routes!(plugin::list_plugins))
        .routes(routes!(plugin::list_community_plugins))
        .routes(routes!(
            plugin::enable_community_plugin,
            plugin::configure_community_plugin,
            plugin::disable_community_plugin
        ))
        .routes(routes!(plugin::list_user_annotations))
        .routes(routes!(plugin::list_admin_plugins))
        .routes(routes!(plugin::update_admin_plugin))
        .routes(routes!(plugin::order_plugins))
        .routes(routes!(plugin::press_card_button))
        .routes(routes!(plugin::read_plugin_notice))
        // A plugin's routes, its views' files, and its capability URLs are its own, so they are
        // not in the OpenAPI document.
        .route(rate_limit::PLUGIN_ASSET, axum::routing::get(plugin::asset))
        .route(
            rate_limit::PLUGIN_CAPABILITY,
            axum::routing::get(plugin::capability),
        )
        .route(
            rate_limit::PLUGIN_ROUTE,
            rate_limit::API_METHODS.iter().fold(
                axum::routing::MethodRouter::new(),
                |router, method| {
                    let method = axum::routing::MethodFilter::try_from(method.clone())
                        .expect("every API method is one a route can be given");
                    router.on(method, plugin::route)
                },
            ),
        )
        // The event stream is a WebSocket and has no OpenAPI representation; its frames are
        // described by `event_schema.json`.
        .route("/events", axum::routing::get(event_stream::event_stream))
}

/// The OpenAPI document of every API route.
pub fn openapi() -> utoipa::openapi::OpenApi {
    let mut openapi = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .nest(API_PREFIX, api_routes())
        .to_openapi();
    rate_limit::document_rate_limits(&mut openapi);
    // Every limit lands on its property, as `schema::limits`' test holds.
    let _misses = schema::limits::document_limits(&mut openapi);
    schema::limits::document_limit_values(&mut openapi);
    openapi
}

/// Handles a request inside `app::events::settle_after`, which settles what it published once
/// it is done (`app::events::settle`): the calls its events changed access to are rechecked,
/// and when it failed after publishing, what it published in a transaction that did not commit,
/// or outside one, is announced as possibly not having happened.
///
/// The request is handled in a task of its own, which runs to its end even when the client goes
/// away part way (closing the connection, or resetting its stream): a request dropped between
/// publishing and committing would otherwise roll back what it announced, and anyone could make
/// every member of a community reload by abandoning their requests at the right moment.
///
/// A handler that only reads, and reads for long, may stop early instead: it takes the
/// request's [`app::search::Abandoned`], which turns true when the client goes away.
async fn settle_after_request(
    axum::extract::State(state): axum::extract::State<GlobalServerContext>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use tracing::Instrument as _;
    let locale = app::locale::current();
    let abandoned = app::search::Abandoned::default();
    request.extensions_mut().insert(abandoned.clone());
    // Dropped with this future, which is when the client has gone, or been answered.
    let _leaving = abandoned.when_dropped();
    let work = app::locale::scope(locale, async move {
        app::events::settle_after(&state, next.run(request), |response| {
            let status = response.status();
            status.is_client_error() || status.is_server_error()
        })
        .await
    })
    .in_current_span();
    match tokio::spawn(work).await {
        Ok(response) => response,
        Err(e) => {
            tracing::error!("a request's handler failed: {e}");
            axum::response::IntoResponse::into_response(ApiError::new(ProblemCode::Internal))
        }
    }
}

/// The headers every answer of the API carries: `nosniff`, so no browser reads one as anything
/// but its type, and `Cache-Control: no-store`, so no cache keeps what one user was answered,
/// unless the handler chose its own caching (an icon, the federation document).
async fn api_response_headers(mut response: axum::response::Response) -> axum::response::Response {
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    headers
        .entry(axum::http::header::CACHE_CONTROL)
        .or_insert(axum::http::HeaderValue::from_static("no-store"));
    response
}

/// What a [`Role::Public`] server's listener needs.
pub struct Serving {
    /// Serves the deployment.
    pub router: axum::Router,
    pub config: Arc<AspenConfig>,
    /// The rate limit suspension in force, which also lifts the listener's address limits for
    /// the networks it covers.
    pub suspension: aspen_limits::suspension::SuspensionState,
    /// Tells the event streams the server is stopping, for the listener to close them first.
    pub stopping: event_stream::Stopping,
}

/// Starts the server's work: connects to the services, starts the metrics listener and the
/// background tasks, and, for a [`Role::Public`] server, which refuses to start without the web
/// client, returns what its listener needs to serve the deployment. `build` is what `/meta/version`
/// names, from [`build!`] in the binary's own crate.
pub async fn start(
    write_schema: bool,
    role: Role,
    build: meta::Build,
) -> Result<Option<Serving>, app::Error> {
    if write_schema {
        schema::write_schemas_and_exit()?;
    }
    serve_context(
        GlobalServerContext::new(&rate_limit::routes(), role).await?,
        role,
        build,
    )
    .await
}

/// As [`start`], for a process that gives the server its configuration and backends itself
/// (`aspen-ul`). The context is answered beside what serves it, for the work the process does
/// with it.
pub async fn start_with(
    role: Role,
    config: app::aspen_config::AspenConfig,
    backends: app::context::Backends,
    build: meta::Build,
) -> Result<(GlobalServerContext, Option<Serving>), app::Error> {
    let context = GlobalServerContext::with(&rate_limit::routes(), role, config, backends).await?;
    let serving = serve_context(context.clone(), role, build).await?;
    Ok((context, serving))
}

async fn serve_context(
    context: GlobalServerContext,
    role: Role,
    build: meta::Build,
) -> Result<Option<Serving>, app::Error> {
    if role == Role::Public {
        web_client::check(&context.config)?;
    }
    if context.config.metrics.enabled {
        aspen_metrics::install(context.config.metrics.listen_addr)
            .map_err(|message| app::Error::Config(config::ConfigError::Message(message)))?;
        metrics::spawn_samplers(context.clone());
    }
    app::context::start_background_tasks(&context).await?;
    if role == Role::PrivateWorker {
        health::serve_for_private_worker(context).await?;
        return Ok(None);
    }
    let stopping = event_stream::Stopping::default();
    // A route layer runs only for matched routes, after routing, so it knows the route's
    // template.
    // Layers run outermost last-added first: metrics see every request, refused ones too.
    let v1 = api_routes()
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            settle_after_request,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            rate_limit::limit_requests,
        ))
        .route_layer(axum::middleware::from_fn(metrics::observe))
        .layer(axum::Extension(Arc::new(meta::Meta::new(build)?)))
        .layer(axum::Extension(stopping.clone()))
        .layer(axum::middleware::map_response(api_response_headers));
    // A page, not an API: the desktop and mobile apps open it in the system browser to run a
    // passkey ceremony (`api::passkey_page`). It is limited like the API.
    let page = OpenApiRouter::<GlobalServerContext>::new()
        .route(
            rate_limit::PASSKEY_PAGE.1,
            axum::routing::get(passkey_page::page),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            rate_limit::limit_requests,
        ))
        .route_layer(axum::middleware::from_fn(metrics::observe));
    // Every unsubscribe link in mail opens this page, which answers mail programs' one-click
    // unsubscribe too (`api::email`).
    let unsubscribe = OpenApiRouter::<GlobalServerContext>::new()
        .route(
            rate_limit::UNSUBSCRIBE_PAGE.1,
            axum::routing::get(email::unsubscribe_page).post(email::unsubscribe),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            rate_limit::limit_requests,
        ))
        .route_layer(axum::middleware::from_fn(metrics::observe));
    // Other deployments read this deployment's document here (`app::federation`).
    let well_known = OpenApiRouter::<GlobalServerContext>::new()
        .route(
            rate_limit::WELL_KNOWN.1,
            axum::routing::get(federation::well_known),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            rate_limit::limit_requests,
        ))
        .route_layer(axum::middleware::from_fn(metrics::observe));
    // Android reads which apps may use this deployment's passkeys here (`api::asset_links`).
    let asset_links = OpenApiRouter::<GlobalServerContext>::new()
        .route(
            rate_limit::ASSET_LINKS.1,
            axum::routing::get(asset_links::asset_links),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            rate_limit::limit_requests,
        ))
        .route_layer(axum::middleware::from_fn(metrics::observe));
    // Where identity providers send the browser back, and post their logouts
    // (`api::identity_provider`). Paths of their own outside the API, registered at each provider.
    let oidc = OpenApiRouter::<GlobalServerContext>::new()
        .route(
            rate_limit::OIDC_CALLBACK.1,
            axum::routing::get(identity_provider::callback),
        )
        .route(
            rate_limit::OIDC_BACK_CHANNEL_LOGOUT.1,
            axum::routing::post(identity_provider::back_channel_logout),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            context.clone(),
            rate_limit::limit_requests,
        ))
        .route_layer(axum::middleware::from_fn(metrics::observe));
    // An invite's page, which checks its own limits (`api::web_client`). A path under `/api/`
    // that no route has, such as a newer version's, is not found rather than a page.
    let web = OpenApiRouter::<GlobalServerContext>::new()
        .route(
            rate_limit::WEB_CLIENT_INVITE.1,
            axum::routing::get(web_client::invite_page),
        )
        .route_layer(axum::middleware::from_fn(metrics::observe))
        .route(
            "/api/{*rest}",
            any(|| async { ApiError::new(ProblemCode::NotFound) }),
        );
    let router = OpenApiRouter::<GlobalServerContext>::new()
        .nest(API_PREFIX, v1)
        .merge(page)
        .merge(unsubscribe)
        .merge(well_known)
        .merge(asset_links)
        .merge(oidc)
        .merge(web);
    // Every other path is the web client's: a file of it, or its page.
    let files = web_client::files(context.clone());
    let config = context.config.clone();
    let request_deadline = Duration::from_secs(config.connections.request_seconds);
    let suspension = context.rate_limiter.suspension().clone();
    let media_store = context.media_store.clone();
    let web = axum::Router::from(router.with_state(context))
        .fallback_service(files)
        .layer(axum::middleware::from_fn_with_state(
            request_deadline,
            deadline::layer,
        ))
        .layer(axum::middleware::from_fn(app::locale::layer))
        .layer(cors_layer());
    // A store in a directory is served by this server too, at an origin of its own; an upload
    // there may take longer than a request's deadline, so it sits outside it.
    let router = match &*media_store {
        app::media_store::MediaStore::Directory(store) => media::by_host(web, store)?,
        app::media_store::MediaStore::S3(_) => web,
    };
    Ok(Some(Serving {
        router,
        config,
        suspension,
        stopping,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use axum::http::header::{CACHE_CONTROL, X_CONTENT_TYPE_OPTIONS};
    use axum::response::IntoResponse as _;

    #[tokio::test]
    async fn api_answers_are_not_kept_unless_their_handler_says_so() {
        let answer = api_response_headers("{}".into_response()).await;
        assert_eq!(answer.headers()[CACHE_CONTROL], "no-store");
        assert_eq!(answer.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");

        let mut icon = "icon".into_response();
        icon.headers_mut().insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=3600"),
        );
        let icon = api_response_headers(icon).await;
        assert_eq!(icon.headers()[CACHE_CONTROL], "public, max-age=3600");
        assert_eq!(icon.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}
