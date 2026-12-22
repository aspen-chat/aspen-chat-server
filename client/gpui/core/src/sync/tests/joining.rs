//! Getting into a community and inviting others (`InviteScreen`, `CreateCommunityForm`,
//! `RegisterLanding`, and `InviteManager`'s reads and writes): an invite read with its community,
//! joining, making a community, a registration link's community invite, and a community's
//! invites a page at a time.

use super::*;
use crate::net::Method;
use crate::store::PagedList;

const JOINED: &str = "cccccccc-cccc-7ccc-8ccc-000000000002";
const JOINED_CHANNEL: &str = "aaaaaaaa-aaaa-7aaa-8aaa-000000000002";
const INVITES: &str = "/api/v1/communities/cccccccc-cccc-7ccc-8ccc-000000000002/invites";

fn joined() -> CommunityId {
    serde_json::from_value(json!(JOINED)).unwrap()
}

fn community_path() -> String {
    format!("/api/v1/communities/{JOINED}")
}

fn invite(code: &str, expires_at: Option<&str>) -> Value {
    record_json(
        "invite",
        json!({ "code": code, "community": JOINED, "expiresAt": expires_at }),
    )
}

/// The query `request` was sent with, as name and value pairs.
fn query(request: &Request) -> Vec<(String, String)> {
    url::Url::parse(&request.url)
        .unwrap()
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

#[test]
fn an_invite_is_read_with_its_community_and_its_end_judged_by_the_deployments_clock() {
    // An hour either side of the deployment's time.
    for (code, ends, expired) in [
        ("past", Some("2027-01-15T07:00:00Z"), true),
        ("future", Some("2027-01-15T09:00:00Z"), false),
        ("never", None, false),
    ] {
        let mut h = live(
            move |request| {
                (path(request) == format!("/api/v1/invites/{code}")).then(|| {
                    json(
                        200,
                        json!({
                            "data": invite(code, ends),
                            "included": { "communities": [
                                record_json("community", json!({ "id": JOINED, "name": "Gardeners" })),
                            ] },
                        }),
                    )
                })
            },
            vec![],
        );
        let lookup = h.pool.run_until(h.sync.lookup_invite(code)).unwrap();
        assert_eq!(lookup.invite.code, code);
        assert_eq!(lookup.community.name, "Gardeners");
        assert_eq!(lookup.expired, expired, "{code}");
        let asked = h.requests(&format!("/api/v1/invites/{code}"));
        assert_eq!(query(&asked[0]), [("include".into(), "community".into())]);
    }
}

#[test]
fn an_invite_unknown_is_the_deployments_not_found_and_one_without_its_community_is_malformed() {
    let mut h = live(
        |request| match path(request).as_str() {
            "/api/v1/invites/gone" => Some(problem(404, "notFound")),
            "/api/v1/invites/bare" => Some(json(
                200,
                json!({ "data": invite("bare", None), "included": {} }),
            )),
            _ => None,
        },
        vec![],
    );
    let gone = h.pool.run_until(h.sync.lookup_invite("gone")).unwrap_err();
    assert!(gone.is(aspen_client_api::ProblemCode::NotFound));
    let bare = h.pool.run_until(h.sync.lookup_invite("bare")).unwrap_err();
    assert!(matches!(bare, Error::Malformed { .. }), "{bare}");
}

/// The names of the sideloads in `names`, as they are sent.
fn sideload_names<T: serde::Serialize>(names: &[T]) -> Vec<String> {
    names
        .iter()
        .map(|name| {
            serde_json::to_value(name)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn joining_sideloads_the_community_and_what_a_read_of_it_does() {
    let joined = sideload_names(&crate::sync::joining::JOIN_SIDELOADS);
    let read = sideload_names(&crate::sync::reads::COMMUNITY_SIDELOADS);
    assert_eq!(joined[0], "community");
    assert_eq!(joined[1..], read[..]);
}

/// What joining or making the community answers: `record`, with the community, its one channel,
/// and the caller's membership beside it.
fn written_with_community(record: Value) -> Response {
    let mut answer = record;
    answer["included"] = json!({
        "communities": [record_json("community", json!({ "id": JOINED, "name": "Gardeners" }))],
        "channels": [record_json("channel", json!({ "id": JOINED_CHANNEL, "community": JOINED }))],
        "userCommunities": [record_json(
            "membership",
            json!({ "community": JOINED, "user": ME, "sortIndex": 3 }),
        )],
    });
    json(201, answer)
}

#[test]
fn joining_holds_the_membership_and_the_community_whole_from_its_answer() {
    let mut h = live(
        |request| {
            (path(request) == format!("{}/members/@me", community_path())).then(|| {
                written_with_community(record_json(
                    "membership",
                    json!({ "community": JOINED, "user": ME, "sortIndex": 3 }),
                ))
            })
        },
        vec![],
    );
    h.pool
        .run_until(h.sync.join_community(joined(), "abc123"))
        .unwrap();
    let sent = h.requests(&format!("{}/members/@me", community_path()));
    assert_eq!(sent[0].method, Method::Put);
    let body: Value = serde_json::from_slice(sent[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body, json!({ "inviteCode": "abc123" }));
    let include = sideload_names(&crate::sync::joining::JOIN_SIDELOADS).join(",");
    assert_eq!(query(&sent[0]), [("include".into(), include)]);
    assert_eq!(h.asked(&community_path()), 0, "no read after");
    let store = h.sync.store();
    assert!(store.is_member(joined()));
    assert_eq!(
        store.community(joined()).map(|c| c.name.as_str()),
        Some("Gardeners")
    );
    assert_eq!(store.channels(joined()).len(), 1);
    assert_eq!(store.community_order(joined()), 3);
}

#[test]
fn a_community_made_is_held_whole_from_its_answer_with_its_maker_a_member() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/communities").then(|| {
                written_with_community(record_json(
                    "community",
                    json!({ "id": JOINED, "name": "Gardeners" }),
                ))
            })
        },
        vec![],
    );
    let made = h
        .pool
        .run_until(h.sync.create_community("Gardeners".into()))
        .unwrap();
    assert_eq!(made.id, joined());
    let sent = h.requests("/api/v1/communities");
    let body: Value = serde_json::from_slice(sent[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["name"], "Gardeners");
    let include = sideload_names(&crate::sync::reads::COMMUNITY_SIDELOADS).join(",");
    assert_eq!(query(&sent[0]), [("include".into(), include)]);
    assert_eq!(h.asked(&community_path()), 0, "no read after");
    let store = h.sync.store();
    assert!(store.is_member(joined()));
    assert_eq!(
        store.community(joined()).map(|c| c.name.as_str()),
        Some("Gardeners")
    );
    assert_eq!(store.channels(joined()).len(), 1);
    assert_eq!(store.community_order(joined()), 3);
}

#[test]
fn a_registration_link_names_its_community_invite_and_one_that_no_longer_works_names_none() {
    let mut h = live(
        |request| match path(request).as_str() {
            "/api/v1/registration-invites/dual" => Some(json(
                200,
                json!({
                    "data": {
                        "code": "dual", "community": JOINED, "communityInvite": "abc123",
                        "expiresAt": null,
                    },
                    "included": {},
                }),
            )),
            "/api/v1/registration-invites/plain" => Some(json(
                200,
                json!({
                    "data": {
                        "code": "plain", "community": null, "communityInvite": null,
                        "expiresAt": null,
                    },
                    "included": {},
                }),
            )),
            "/api/v1/registration-invites/gone" => Some(problem(404, "notFound")),
            "/api/v1/registration-invites/broken" => Some(problem(500, "internal")),
            _ => None,
        },
        vec![],
    );
    let read = |h: &mut Harness, code: &str| {
        let sync = h.sync.clone();
        let code = code.to_owned();
        h.pool
            .run_until(async move { sync.registration_community_invite(&code).await })
    };
    assert_eq!(read(&mut h, "dual").unwrap().as_deref(), Some("abc123"));
    assert_eq!(read(&mut h, "plain").unwrap(), None);
    assert_eq!(read(&mut h, "gone").unwrap(), None);
    assert!(read(&mut h, "broken").is_err());
}

#[test]
fn invites_are_read_a_page_at_a_time_by_the_cursor_until_the_deployment_gives_none() {
    let mut h = live(
        |request| {
            (path(request) == INVITES).then(|| {
                let after = query(request)
                    .into_iter()
                    .find(|(name, _)| name == "cursor")
                    .map(|(_, value)| value);
                match after.as_deref() {
                    None => json(
                        200,
                        json!({
                            "data": [invite("newer", None)],
                            "nextCursor": "page2",
                        }),
                    ),
                    Some("page2") => json(
                        200,
                        json!({ "data": [invite("older", None)], "nextCursor": null }),
                    ),
                    Some(other) => panic!("asked after {other}"),
                }
            })
        },
        vec![],
    );
    h.pool
        .run_until(h.sync.load_invites(joined(), false))
        .unwrap();
    assert!(!h.sync.store().list_complete(PagedList::Invites(joined())));
    h.pool
        .run_until(h.sync.load_invites(joined(), true))
        .unwrap();
    {
        let store = h.sync.store();
        let codes: Vec<&str> = store
            .invites(joined())
            .iter()
            .map(|invite| invite.code.as_str())
            .collect();
        assert_eq!(codes.len(), 2);
        assert!(codes.contains(&"newer") && codes.contains(&"older"));
        assert!(store.list_complete(PagedList::Invites(joined())));
    }
    // A short page or a full one, the cursor alone says whether there is more.
    h.pool
        .run_until(h.sync.load_invites(joined(), true))
        .unwrap();
    assert_eq!(h.asked(INVITES), 2);
    let pages = h.requests(INVITES);
    assert!(query(&pages[0]).contains(&("limit".into(), LIST_PAGE.to_string())));
    assert!(query(&pages[1]).contains(&("cursor".into(), "page2".into())));
    // A first page read again replaces what was held.
    h.pool
        .run_until(h.sync.load_invites(joined(), false))
        .unwrap();
    let store = h.sync.store();
    let codes: Vec<&str> = store
        .invites(joined())
        .iter()
        .map(|invite| invite.code.as_str())
        .collect();
    assert_eq!(codes, ["newer"]);
}

#[test]
fn an_invite_made_given_a_new_end_and_revoked_is_held_so_at_once() {
    let mut h = live(
        |request| match (request.method, path(request).as_str()) {
            (Method::Post, INVITES) => {
                Some(json(201, invite("mine", Some("2027-01-22T08:00:00Z"))))
            }
            (Method::Patch, "/api/v1/invites/mine") => Some(json(200, invite("mine", None))),
            (Method::Delete, "/api/v1/invites/mine") => Some(Response {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }),
            _ => None,
        },
        vec![],
    );
    let week = "2027-01-22T08:00:00Z".parse().unwrap();
    h.pool
        .run_until(
            h.sync
                .create_invite(joined(), Some(week), Some("mine".into())),
        )
        .unwrap();
    let made: Value =
        serde_json::from_slice(h.requests(INVITES)[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(
        made,
        json!({ "customCode": "mine", "expiresAt": "2027-01-22T08:00:00Z" })
    );
    assert_eq!(
        h.sync
            .store()
            .invite("mine")
            .and_then(|invite| invite.expires_at),
        Some(week)
    );
    h.pool
        .run_until(h.sync.update_invite("mine", None))
        .unwrap();
    let changed: Value = serde_json::from_slice(
        h.requests("/api/v1/invites/mine")[0]
            .body
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    // Never ending is said as `null`, not left out, which would change nothing.
    assert_eq!(changed, json!({ "expiresAt": null }));
    assert_eq!(
        h.sync
            .store()
            .invite("mine")
            .map(|invite| invite.expires_at),
        Some(None)
    );
    h.pool.run_until(h.sync.revoke_invite("mine")).unwrap();
    assert!(h.sync.store().invite("mine").is_none());
}

#[test]
fn invite_links_are_under_the_web_client_and_name_the_deployment_as_its_bootstrap_read_it() {
    let mut h = live(
        |request| {
            (path(request) == "/api/v1/auth/methods").then(|| methods(Some("Chat.Example:8443")))
        },
        vec![],
    );
    let links = h.pool.run_until(h.sync.invite_links(None));
    assert_eq!(
        links.link("Xy9"),
        format!("{ORIGIN}/invite/Xy9?at=chat.example:8443")
    );
    // Read once, with the bootstrap, and not again for the links.
    assert_eq!(h.asked("/api/v1/auth/methods"), 1);
    // The home goes by that name as well as by the address this client reaches it at, so the
    // invites it shares open here.
    let homes = h.sync.home_names();
    assert_eq!(
        homes,
        vec![
            crate::route::home_host(ORIGIN).unwrap(),
            "chat.example:8443".to_owned()
        ]
    );
    assert_eq!(
        crate::route::invite_destination("Xy9", "chat.example:8443", &homes),
        crate::route::Destination::Invite("Xy9".to_owned())
    );
    h.run();
}

#[test]
fn a_home_outside_federation_goes_by_its_address_alone() {
    let mut h = live(|_| None, vec![]);
    assert_eq!(
        h.sync.home_names(),
        vec![crate::route::home_host(ORIGIN).unwrap()]
    );
    assert_eq!(
        h.pool.run_until(h.sync.invite_links(None)).link("abc"),
        format!("{ORIGIN}/invite/abc")
    );
    h.run();
}

#[test]
fn invite_links_fall_back_to_the_page_then_the_app_and_name_no_deployment_that_cannot_say() {
    let deployment_fails = |request: &Request| match path(request).as_str() {
        "/api/v1/deployment" => Some(problem(404, "notFound")),
        _ => None,
    };
    let mut h = harness(deployment_fails, vec![]);
    let links = h
        .pool
        .run_until(h.sync.invite_links(Some("https://page.example".into())));
    assert_eq!(links.link("abc"), "https://page.example/invite/abc");
    let links = h.pool.run_until(h.sync.invite_links(None));
    assert_eq!(links.link("abc"), "aspen://app/invite/abc");
    h.run();
}
