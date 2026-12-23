use super::*;
use crate::net::{
    ClientOptions, DeviceCredentialStore, MemoryDeviceCredentialStore, MemorySessionStore, Request,
    Response, Session, SessionStore, UnrecordedSession,
};
use crate::testing::{Script, ScriptedTransport, Solved, TestRuntime, json, path, problem};
use futures::executor::LocalPool;
use futures::task::LocalSpawnExt;
use serde_json::json;
use std::collections::HashMap;

const HOME: &str = "https://home.example";
const LATER: &str = "2030-01-01T00:00:00Z";
const USER: &str = "0190f0a0-0000-7000-8000-000000000001";

/// Stands in for a deployment's sync, noting what it was told.
#[derive(Clone, Default)]
struct FakeSync(Rc<RefCell<Vec<&'static str>>>);

impl DeploymentSync for FakeSync {
    fn start(&self) {
        self.0.borrow_mut().push("start");
    }

    fn stop(&self) {
        self.0.borrow_mut().push("stop");
    }
}

fn session() -> Session {
    Session {
        user_id: serde_json::from_value(json!(USER)).unwrap(),
        refresh_token: "refresh".into(),
        session_token: "token".into(),
        session_token_expires: LATER.into(),
        two_factor_enrollment_required: false,
        email_verification_required: false,
        server: None,
    }
}

fn methods(version: u32, minimum: u32) -> Response {
    methods_with(version, minimum, &[])
}

fn methods_with(version: u32, minimum: u32, capabilities: &[&str]) -> Response {
    json(
        200,
        json!({
            "federationDomain": null, "identityProviders": [], "passkeys": null,
            "protocol": { "version": version, "minimum": minimum, "capabilities": capabilities },
            "push": null,
            "registrationInviteRequired": false,
            "software": { "name": "aspen", "version": "1" }, "twoFactorRequired": false,
        }),
    )
}

fn signed_in() -> Response {
    json(
        200,
        json!({
            "userId": USER, "refreshToken": "r", "sessionToken": "abroad",
            "sessionTokenExpires": LATER, "twoFactorEnrollmentRequired": false,
        }),
    )
}

/// What the home holds: the deployments it lists as the user's, which an assertion asked for
/// without `onlyWhileUsed` adds to and forgetting one takes from, as the server's do.
struct Home {
    listed: RefCell<Vec<String>>,
    /// Whether it heeds `onlyWhileUsed`, as a home supporting [`ASSERTION_ONLY_WHILE_USED`] does;
    /// one that does not lists each deployment it asserts the user to.
    heeds_only_while_used: Cell<bool>,
}

impl Home {
    fn lists(&self, domain: &str) -> bool {
        self.listed.borrow().iter().any(|listed| listed == domain)
    }

    fn answer(&self, request: &Request) -> Response {
        match path(request).as_str() {
            "/api/v1/auth/methods" => {
                let heeds = self.heeds_only_while_used.get();
                methods_with(
                    1,
                    1,
                    if heeds {
                        &[ASSERTION_ONLY_WHILE_USED]
                    } else {
                        &[]
                    },
                )
            }
            "/api/v1/users/@me/foreign-deployments" => {
                let listed: Vec<serde_json::Value> = self
                    .listed
                    .borrow()
                    .iter()
                    .map(|domain| json!({ "domain": domain, "firstUsedAt": LATER, "lastUsedAt": LATER }))
                    .collect();
                json(200, json!({ "data": listed }))
            }
            "/api/v1/auth/assertions" => {
                let body: serde_json::Value =
                    serde_json::from_slice(request.body.as_deref().unwrap_or(b"{}")).unwrap();
                let audience = body["audience"].as_str().unwrap();
                let only_while_used =
                    self.heeds_only_while_used.get() && body["onlyWhileUsed"] == json!(true);
                if !self.lists(audience) {
                    if only_while_used {
                        return problem(409, "deploymentLeft");
                    }
                    self.listed.borrow_mut().push(audience.to_owned());
                }
                json(
                    200,
                    json!({
                        "assertion": format!("for {audience}"),
                        "audience": audience, "expiresAt": LATER,
                    }),
                )
            }
            forget if forget.starts_with("/api/v1/users/@me/foreign-deployments/") => {
                let domain = &forget["/api/v1/users/@me/foreign-deployments/".len()..];
                self.listed.borrow_mut().retain(|listed| listed != domain);
                Response {
                    status: 204,
                    headers: Vec::new(),
                    body: Vec::new(),
                }
            }
            _ => problem(404, "notFound"),
        }
    }
}

/// The home, every other deployment, and what each was asked.
struct Harness {
    deployments: Deployments<FakeSync>,
    pool: LocalPool,
    runtime: Rc<TestRuntime>,
    home: Rc<Script>,
    held_at_home: Rc<Home>,
    /// Each other deployment's script, by domain, made as its client is.
    abroad: Rc<RefCell<HashMap<String, Rc<Script>>>>,
    /// Each sync made, by the domain of its client.
    syncs: Rc<RefCell<Vec<(String, FakeSync)>>>,
    stopped: Rc<Cell<usize>>,
}

fn client(base_url: &str, script: &Rc<Script>, runtime: &Rc<TestRuntime>, held: bool) -> Client {
    let sessions = MemorySessionStore::default();
    if held {
        sessions.save(&session());
    }
    // These deployments answer without a device credential; one held earns none first.
    let devices = MemoryDeviceCredentialStore::default();
    devices.save("held");
    Client::new(ClientOptions {
        base_url: base_url.into(),
        loopback_plain_text: false,
        transport: Rc::new(ScriptedTransport(Rc::clone(script))),
        runtime: Rc::clone(runtime) as Rc<dyn Runtime>,
        sessions: Box::new(sessions),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(devices),
        clock: None,
        solver: Rc::new(Solved(None)),
    })
    .unwrap()
}

/// `listed` are the deployments the home lists; `abroad` answers each other deployment's
/// requests, given its domain.
fn harness(listed: &[&str], abroad: impl Fn(&str, &Request) -> Response + 'static) -> Harness {
    harness_over(listed, false, Rc::default(), abroad)
}

/// [`harness`] whose clients abroad hold a session there when `held`, noting each sync made in
/// `syncs`.
fn harness_over(
    listed: &[&str],
    held: bool,
    syncs: Rc<RefCell<Vec<(String, FakeSync)>>>,
    abroad: impl Fn(&str, &Request) -> Response + 'static,
) -> Harness {
    let runtime = TestRuntime::new(1_800_000_000_000, 0.5);
    let held_at_home = Rc::new(Home {
        listed: RefCell::new(listed.iter().map(|domain| (*domain).to_owned()).collect()),
        heeds_only_while_used: Cell::new(true),
    });
    let home = Script::new({
        let held_at_home = Rc::clone(&held_at_home);
        move |request| held_at_home.answer(request)
    });
    let scripts: Rc<RefCell<HashMap<String, Rc<Script>>>> = Rc::default();
    let stopped = Rc::new(Cell::new(0));
    let pool = LocalPool::new();
    let spawner = pool.spawner();
    let abroad = Rc::new(abroad);
    let deployments = Deployments::new(DeploymentsOptions {
        home: client(HOME, &home, &runtime, true),
        client: Box::new({
            let (scripts, runtime) = (Rc::clone(&scripts), Rc::clone(&runtime));
            move |domain| {
                let answer = Rc::clone(&abroad);
                let named = domain.to_owned();
                let script = Script::new(move |request| answer(&named, request));
                scripts
                    .borrow_mut()
                    .insert(domain.to_owned(), Rc::clone(&script));
                client(&deployment_url(domain), &script, &runtime, held)
            }
        }),
        sync: Box::new({
            let syncs = Rc::clone(&syncs);
            move |client| {
                let sync = FakeSync::default();
                syncs
                    .borrow_mut()
                    .push((client.base_url().to_owned(), sync.clone()));
                sync
            }
        }),
        sync_stopped: Box::new({
            let stopped = Rc::clone(&stopped);
            move |_| stopped.set(stopped.get() + 1)
        }),
        runtime: Rc::clone(&runtime) as Rc<dyn Runtime>,
        spawn: Rc::new(move |work| spawner.spawn_local(work).unwrap()),
    });
    Harness {
        deployments,
        pool,
        runtime,
        home,
        held_at_home,
        abroad: scripts,
        syncs,
        stopped,
    }
}

/// Answers as a deployment of protocol version 1 that signs in by assertion.
fn welcoming(_: &str, request: &Request) -> Response {
    match path(request).as_str() {
        "/api/v1/auth/methods" => methods(1, 1),
        "/api/v1/auth/federated-sign-in" => signed_in(),
        "/api/v1/auth/logout" => Response {
            status: 204,
            headers: Vec::new(),
            body: Vec::new(),
        },
        _ => problem(404, "notFound"),
    }
}

impl Harness {
    fn start(&mut self) {
        let deployments = self.deployments.clone();
        self.pool.run_until(deployments.start());
    }

    fn status(&self, domain: &str) -> Option<DeploymentStatus> {
        self.deployments.get(domain).map(|d| d.status)
    }

    fn sent_to(&self, domain: &str) -> Vec<String> {
        self.abroad.borrow()[domain].paths()
    }
}

#[test]
fn signs_in_to_each_deployment_the_home_lists_with_an_assertion_and_starts_its_sync() {
    let mut h = harness(&["b.example", "c.example:8443"], welcoming);
    h.start();
    assert_eq!(h.status("b.example"), Some(DeploymentStatus::Ready));
    assert_eq!(h.status("c.example:8443"), Some(DeploymentStatus::Ready));
    assert_eq!(
        h.sent_to("b.example"),
        ["/api/v1/auth/methods", "/api/v1/auth/federated-sign-in"]
    );
    let signed_in = h.home.sent.borrow();
    let audiences: Vec<String> = signed_in
        .iter()
        .filter(|request| path(request) == "/api/v1/auth/assertions")
        .map(|request| String::from_utf8(request.body.clone().unwrap()).unwrap())
        .collect();
    assert_eq!(audiences.len(), 2);
    assert!(audiences.iter().any(|body| body.contains("c.example:8443")));
    let syncs = h.syncs.borrow();
    assert_eq!(syncs.len(), 2);
    assert!(syncs.iter().any(|(url, _)| url == "https://c.example:8443"));
    assert!(syncs.iter().all(|(_, sync)| *sync.0.borrow() == ["start"]));
    let b = h.deployments.get("b.example").unwrap();
    assert_eq!(b.client.session().unwrap().session_token, "abroad");
}

#[test]
fn a_deployment_sharing_no_protocol_version_is_not_signed_in_to() {
    let mut h = harness(&["new.example"], |_, request| {
        match path(request).as_str() {
            "/api/v1/auth/methods" => methods(4, 2),
            _ => problem(404, "notFound"),
        }
    });
    h.start();
    assert_eq!(
        h.status("new.example"),
        Some(DeploymentStatus::Incompatible)
    );
    assert_eq!(h.sent_to("new.example"), ["/api/v1/auth/methods"]);
    assert!(h.syncs.borrow().is_empty());
    let joined = h.pool.run_until(h.deployments.join("new.example", None));
    assert!(matches!(joined, Err(Refusal::Incompatible)));
}

#[test]
fn a_session_held_there_starts_the_sync_beside_the_protocol_check() {
    let syncs: Rc<RefCell<Vec<(String, FakeSync)>>> = Rc::default();
    let started_first = Rc::new(Cell::new(false));
    let (made, noted) = (Rc::clone(&syncs), Rc::clone(&started_first));
    let mut h = harness_over(&["b.example"], true, syncs, move |domain, request| {
        if path(request) == "/api/v1/auth/methods" {
            noted.set(
                made.borrow()
                    .iter()
                    .any(|(_, sync)| *sync.0.borrow() == ["start"]),
            );
        }
        welcoming(domain, request)
    });
    h.start();
    assert!(started_first.get(), "started before the check answered");
    assert_eq!(h.status("b.example"), Some(DeploymentStatus::Ready));
    assert_eq!(h.sent_to("b.example"), ["/api/v1/auth/methods"]);
    let syncs = h.syncs.borrow();
    assert_eq!(syncs.len(), 1);
    assert_eq!(
        *syncs[0].1.0.borrow(),
        ["start", "start"],
        "started once more, which goes on"
    );
    assert_eq!(h.stopped.get(), 0);
}

#[test]
fn a_sync_started_beside_a_check_that_fails_is_stopped_for_good() {
    let refused = |_: &str, request: &Request| match path(request).as_str() {
        "/api/v1/auth/methods" => problem(403, "federationRefused"),
        _ => problem(404, "notFound"),
    };
    let incompatible = |_: &str, request: &Request| match path(request).as_str() {
        "/api/v1/auth/methods" => methods(4, 2),
        _ => problem(404, "notFound"),
    };
    for (answer, status) in [
        (
            Box::new(refused) as Box<dyn Fn(&str, &Request) -> Response>,
            DeploymentStatus::Failed,
        ),
        (Box::new(incompatible), DeploymentStatus::Incompatible),
    ] {
        let mut h = harness_over(&["b.example"], true, Rc::default(), answer);
        h.start();
        assert_eq!(h.status("b.example"), Some(status));
        let deployment = h.deployments.get("b.example").unwrap();
        assert!(deployment.sync.is_none());
        let syncs = h.syncs.borrow();
        assert_eq!(syncs.len(), 1);
        assert_eq!(*syncs[0].1.0.borrow(), ["start", "stop"]);
        assert_eq!(h.stopped.get(), 1);
    }
}

#[test]
fn a_refusal_fails_with_the_reason_and_joining_tries_again() {
    let refuse = Rc::new(Cell::new(true));
    let refusing = Rc::clone(&refuse);
    let mut h = harness(&["b.example"], move |domain, request| {
        if refusing.get() && path(request) == "/api/v1/auth/federated-sign-in" {
            problem(403, "federationRefused")
        } else {
            welcoming(domain, request)
        }
    });
    h.start();
    let failed = h.deployments.get("b.example").unwrap();
    assert_eq!(failed.status, DeploymentStatus::Failed);
    assert!(matches!(
        failed.failure,
        Some(Failure::Refused(ref error)) if error.is(aspen_client_api::ProblemCode::FederationRefused)
    ));
    refuse.set(false);
    let joined = h
        .pool
        .run_until(h.deployments.join("b.example", Some("invite".into())))
        .unwrap();
    assert_eq!(joined.status, DeploymentStatus::Ready);
    assert_eq!(joined.failure, None);
    let sent = h.abroad.borrow()["b.example"].sent.borrow().clone();
    assert!(
        sent.last()
            .and_then(|request| request.body.clone())
            .and_then(|body| String::from_utf8(body).ok())
            .is_some_and(|body| body.contains("\"inviteCode\":\"invite\""))
    );
}

#[test]
fn a_lost_session_is_replaced_through_the_home_once_per_interval() {
    let mut h = harness(&["b.example"], welcoming);
    h.start();
    let first = h.syncs.borrow()[0].1.clone();
    // It ends within the interval of the one just made: nothing is asked for.
    h.deployments
        .get("b.example")
        .unwrap()
        .client
        .forget_session();
    h.pool.run_until_stalled();
    assert_eq!(*first.0.borrow(), ["start", "stop"]);
    assert_eq!(h.stopped.get(), 1);
    let failed = h.deployments.get("b.example").unwrap();
    assert_eq!(failed.status, DeploymentStatus::Failed);
    assert_eq!(failed.failure, Some(Failure::SignedOut));
    assert_eq!(h.syncs.borrow().len(), 1);
    // Past the interval, one ending is replaced, with a sync of its own.
    let joined = h.pool.run_until(h.deployments.join("b.example", None));
    assert!(joined.is_ok());
    h.runtime
        .now
        .set(h.runtime.now.get() + REACQUIRE_INTERVAL_MS);
    h.deployments
        .get("b.example")
        .unwrap()
        .client
        .forget_session();
    h.pool.run_until_stalled();
    assert_eq!(h.status("b.example"), Some(DeploymentStatus::Ready));
    assert_eq!(h.syncs.borrow().len(), 3);
    let signed_in = h
        .sent_to("b.example")
        .iter()
        .filter(|sent| *sent == "/api/v1/auth/federated-sign-in")
        .count();
    assert_eq!(signed_in, 3);
}

#[test]
fn following_the_home_signs_in_or_out_and_leaves_alone_what_is_in_use() {
    let mut h = harness(&["b.example"], welcoming);
    h.start();
    // Already used here: nothing more is asked.
    h.deployments.follow("b.example", true);
    h.pool.run_until_stalled();
    assert_eq!(h.sent_to("b.example").len(), 2);
    // Another device began using one, which the home lists from then on.
    h.held_at_home.listed.borrow_mut().push("c.example".into());
    h.deployments.follow("c.example", true);
    h.pool.run_until_stalled();
    assert_eq!(h.status("c.example"), Some(DeploymentStatus::Ready));
    // Another device left one: signed out here, without asking the home to forget it.
    h.deployments.follow("b.example", false);
    h.pool.run_until_stalled();
    assert_eq!(h.status("b.example"), None);
    assert_eq!(
        h.sent_to("b.example").last().map(String::as_str),
        Some("/api/v1/auth/logout")
    );
    assert!(
        !h.home
            .paths()
            .iter()
            .any(|sent| sent.starts_with("/api/v1/users/@me/foreign-deployments/"))
    );
    // One never used is nothing to leave.
    h.deployments.follow("d.example", false);
    assert_eq!(h.deployments.list().len(), 1);
}

/// Whether the home was asked to assert the user to any deployment.
fn asserted(h: &Harness) -> bool {
    h.home
        .paths()
        .iter()
        .any(|sent| sent == "/api/v1/auth/assertions")
}

#[test]
fn a_deployment_left_before_following_it_begins_is_not_signed_in_to() {
    let mut h = harness(&[], welcoming);
    h.start();
    // Both words are heard before the work of the first begins, as in one batch of events.
    h.deployments.follow("b.example", true);
    assert_eq!(h.status("b.example"), Some(DeploymentStatus::Connecting));
    h.deployments.follow("b.example", false);
    h.pool.run_until_stalled();
    assert!(h.deployments.list().is_empty());
    // An assertion would list it at home again.
    assert!(!asserted(&h));
}

#[test]
fn a_deployment_left_while_following_it_is_under_way_is_not_signed_in_to() {
    // The word that it was left comes while the ways to sign in there are asked for.
    let leaving: Rc<RefCell<Option<Deployments<FakeSync>>>> = Rc::default();
    let mut h = harness(&[], {
        let leaving = Rc::clone(&leaving);
        move |domain, request| {
            if path(request) == "/api/v1/auth/methods"
                && let Some(deployments) = leaving.borrow_mut().take()
            {
                deployments.follow(domain, false);
            }
            welcoming(domain, request)
        }
    });
    h.start();
    *leaving.borrow_mut() = Some(h.deployments.clone());
    h.deployments.follow("b.example", true);
    h.pool.run_until_stalled();
    assert!(h.deployments.list().is_empty());
    assert_eq!(h.sent_to("b.example"), ["/api/v1/auth/methods"]);
    // An assertion would list it at home again.
    assert!(!asserted(&h));
}

/// The bodies of the assertions the home was asked for, in order.
fn assertions_asked(h: &Harness) -> Vec<serde_json::Value> {
    h.home
        .sent
        .borrow()
        .iter()
        .filter(|request| path(request) == "/api/v1/auth/assertions")
        .map(|request| serde_json::from_slice(request.body.as_deref().unwrap()).unwrap())
        .collect()
}

#[test]
fn joining_has_the_home_list_it_and_the_rest_asks_only_while_it_does() {
    let mut h = harness(&["b.example"], welcoming);
    h.start();
    let joined = h.pool.run_until(h.deployments.join("c.example", None));
    assert_eq!(joined.map(|c| c.status), Ok(DeploymentStatus::Ready));
    // Starting carries on a use the home lists; joining begins one.
    assert_eq!(
        assertions_asked(&h),
        [
            json!({ "audience": "b.example", "onlyWhileUsed": true }),
            json!({ "audience": "c.example" }),
        ]
    );
    assert!(h.held_at_home.lists("c.example"));
}

#[test]
fn a_deployment_the_home_no_longer_lists_is_closed_quietly() {
    // Another device's word that it began using one comes after it was left again, whose word
    // is still on its way.
    let mut h = harness(&[], welcoming);
    h.start();
    let heard = Rc::new(Cell::new(0));
    let _subscription = h.deployments.subscribe(Rc::new({
        let heard = Rc::clone(&heard);
        move || heard.set(heard.get() + 1)
    }));
    h.deployments.follow("b.example", true);
    h.pool.run_until_stalled();
    assert!(h.deployments.list().is_empty());
    assert!(heard.get() >= 2);
    assert_eq!(
        assertions_asked(&h),
        [json!({ "audience": "b.example", "onlyWhileUsed": true })]
    );
    assert!(!h.held_at_home.lists("b.example"));
    assert_eq!(h.sent_to("b.example"), ["/api/v1/auth/methods"]);
    assert!(h.syncs.borrow().is_empty());
    // Its word that it was left finds nothing to close.
    h.deployments.follow("b.example", false);
    assert!(h.deployments.list().is_empty());
}

#[test]
fn a_home_without_only_while_used_is_asked_as_for_a_join() {
    let mut h = harness(&[], welcoming);
    h.held_at_home.heeds_only_while_used.set(false);
    h.start();
    h.deployments.follow("b.example", true);
    h.pool.run_until_stalled();
    assert_eq!(h.status("b.example"), Some(DeploymentStatus::Ready));
    assert_eq!(assertions_asked(&h), [json!({ "audience": "b.example" })]);
}

#[test]
fn leaving_signs_out_there_and_asks_the_home_to_forget_it() {
    let mut h = harness(&["b.example", "c.example"], welcoming);
    h.start();
    let left = h.pool.run_until(h.deployments.leave("b.example"));
    assert_eq!(left, Ok(()));
    assert_eq!(h.status("b.example"), None);
    assert_eq!(h.stopped.get(), 1);
    assert!(
        h.home
            .paths()
            .contains(&"/api/v1/users/@me/foreign-deployments/b.example".to_owned())
    );
    let deployments = h.deployments.clone();
    h.pool.run_until(deployments.sign_out_all());
    assert!(h.deployments.list().is_empty());
    assert_eq!(h.stopped.get(), 2);
    assert_eq!(
        h.sent_to("c.example").last().map(String::as_str),
        Some("/api/v1/auth/logout")
    );
}

#[test]
fn signing_out_everywhere_lets_go_at_once_and_outlasts_a_stop() {
    let mut h = harness(&["b.example", "c.example"], welcoming);
    h.start();
    let signing_out = h.deployments.sign_out_all();
    // The home's screen is dropped as its session ends, before the sign-out is polled.
    h.deployments.stop();
    assert!(h.deployments.list().is_empty());
    h.pool.run_until(signing_out);
    for domain in ["b.example", "c.example"] {
        assert_eq!(
            h.sent_to(domain).last().map(String::as_str),
            Some("/api/v1/auth/logout"),
            "{domain}"
        );
    }
}

#[test]
fn listeners_hear_each_change() {
    let mut h = harness(&["b.example"], welcoming);
    let heard = Rc::new(Cell::new(0));
    let counting = Rc::clone(&heard);
    let subscription = h
        .deployments
        .subscribe(Rc::new(move || counting.set(counting.get() + 1)));
    h.start();
    assert!(heard.get() >= 2);
    drop(subscription);
    let before = heard.get();
    h.deployments.stop();
    assert_eq!(heard.get(), before);
    assert!(h.deployments.list().is_empty());
}
