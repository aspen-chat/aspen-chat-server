use super::*;
use crate::testing::{Script, ScriptedTransport, Solved, TestRuntime, json, path, problem};
use futures::FutureExt;
use futures::channel::oneshot;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const ORIGIN: &str = "https://chat.example.org";

fn session(token: &str, expires: &str) -> Session {
    Session {
        user_id: serde_json::from_str(r#""0190f0a0-0000-7000-8000-000000000001""#).unwrap(),
        refresh_token: "refresh".into(),
        session_token: token.into(),
        session_token_expires: expires.into(),
        two_factor_enrollment_required: false,
        email_verification_required: false,
        server: None,
    }
}

struct Harness {
    client: Client,
    script: Rc<Script>,
    runtime: Rc<TestRuntime>,
}

fn harness(
    held: Option<Session>,
    solver: Rc<dyn PuzzleSolver>,
    respond: impl Fn(&Request) -> Response + 'static,
) -> Harness {
    harness_over(
        held,
        solver,
        Script::new(respond),
        ScriptedTransport,
        MemoryDeviceCredentialStore::default(),
    )
}

/// [`harness`], sending through what `transport` makes of the script, the device holding what
/// `devices` does.
fn harness_over<T: Transport + 'static>(
    held: Option<Session>,
    solver: Rc<dyn PuzzleSolver>,
    script: Rc<Script>,
    transport: impl FnOnce(Rc<Script>) -> T,
    devices: MemoryDeviceCredentialStore,
) -> Harness {
    let runtime = TestRuntime::new(1_800_000_000_000, 0.5);
    let sessions = MemorySessionStore::default();
    if let Some(held) = &held {
        sessions.save(held);
    }
    let client = Client::new(ClientOptions {
        base_url: ORIGIN.into(),
        loopback_plain_text: false,
        transport: Rc::new(transport(Rc::clone(&script))),
        runtime: Rc::clone(&runtime) as Rc<dyn Runtime>,
        sessions: Box::new(sessions),
        unrecorded_session: UnrecordedSession::Adopt,
        devices: Box::new(devices),
        clock: None,
        solver,
    })
    .unwrap();
    Harness {
        client,
        script,
        runtime,
    }
}

/// [`harness`] over a device that already holds a credential, for a deployment that answers
/// what it is asked without one, whose calls that ask for one would otherwise earn one first.
fn harness_holding_device(
    solver: Rc<dyn PuzzleSolver>,
    respond: impl Fn(&Request) -> Response + 'static,
) -> Harness {
    let devices = MemoryDeviceCredentialStore::default();
    devices.save("held");
    harness_over(
        None,
        solver,
        Script::new(respond),
        ScriptedTransport,
        devices,
    )
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(held, _)| held == name)
        .map(|(_, value)| value.as_str())
}

const LATER: &str = "2030-01-01T00:00:00Z";

fn me() -> aspen_client_api::Call<serde_json::Value> {
    aspen_client_api::Call::new(
        Method::Get,
        "me",
        "/api/v1/users/@me".into(),
        vec![],
        vec![],
        None,
        |_, body| serde_json::from_slice(body),
    )
}

#[test]
fn a_plain_address_is_refused_but_where_loopback_is_allowed() {
    let parse = |text: &str| url::Url::parse(text).unwrap();
    assert!(securely_reached(&parse("https://chat.example.org"), false));
    assert!(!securely_reached(&parse("http://chat.example.org"), true));
    assert!(!securely_reached(&parse("http://localhost:8000"), false));
    assert!(securely_reached(&parse("http://localhost:8000"), true));
    assert!(securely_reached(&parse("http://a.localhost"), true));
    assert!(securely_reached(&parse("http://127.0.0.9"), true));
    assert!(securely_reached(&parse("http://[::1]:8000"), true));
    assert!(!securely_reached(&parse("http://[::2]"), true));
    assert!(!securely_reached(&parse("ftp://localhost"), true));
}

#[test]
fn a_problem_keeps_a_code_this_build_lacks() {
    let read = Problem::read(&problem(400, "somethingNewer").body).unwrap();
    assert_eq!(read.code, Code::Unknown("somethingNewer".into()));
    let read = Problem::read(&problem(404, "notFound").body).unwrap();
    assert!(read.code.is(aspen_client_api::ProblemCode::NotFound));
    assert!(Problem::read(b"<html>bad gateway</html>").is_none());
    assert!(Problem::read(br#"{"code": "notFound"}"#).is_none());
}

#[test]
fn a_session_without_a_readable_expiry_is_refreshed() {
    let now = 1_800_000_000_000;
    assert!(session("t", "not a time").expires_soon(60_000, now));
    assert!(!session("t", LATER).expires_soon(60_000, now));
    // 2027-01-15T08:00:00Z is 1_800_000_000_000 ms.
    assert!(session("t", "2027-01-15T08:00:59Z").expires_soon(60_000, now));
    assert!(!session("t", "2027-01-15T08:01:01Z").expires_soon(60_000, now));
}

#[test]
fn every_request_names_the_languages_shown() {
    let h = harness(Some(session("old", LATER)), Rc::new(Solved(None)), |_| {
        json(200, serde_json::json!({}))
    });
    futures::executor::block_on(h.client.call(me())).unwrap();
    let sent = h.script.sent.borrow();
    assert_eq!(header(&sent[0], "accept-language"), Some("en"));
    assert_eq!(header(&sent[0], "authorization"), Some("Bearer old"));
}

#[test]
fn requests_refused_together_refresh_once_and_are_sent_again() {
    let refreshes = Rc::new(Cell::new(0));
    let counted = Rc::clone(&refreshes);
    let h = harness(
        Some(session("old", LATER)),
        Rc::new(Solved(None)),
        move |request| match path(request).as_str() {
            "/api/v1/auth/token-refresh" => {
                counted.set(counted.get() + 1);
                json(
                    200,
                    serde_json::json!({ "sessionToken": "new", "sessionTokenExpires": LATER }),
                )
            }
            _ if header(request, "authorization") == Some("Bearer new") => {
                json(200, serde_json::json!({ "ok": true }))
            }
            _ => problem(401, "unauthorized"),
        },
    );
    let (first, second) = futures::executor::block_on(futures::future::join(
        h.client.call(me()),
        h.client.call(me()),
    ));
    assert_eq!(first.unwrap()["ok"], true);
    assert_eq!(second.unwrap()["ok"], true);
    assert_eq!(refreshes.get(), 1);
    assert_eq!(h.client.session().unwrap().session_token, "new");
}

#[test]
fn a_refused_refresh_token_signs_out() {
    let h = harness(Some(session("old", LATER)), Rc::new(Solved(None)), |_| {
        problem(401, "unauthorized")
    });
    let heard = Rc::new(RefCell::new(Vec::new()));
    let noted = Rc::clone(&heard);
    let _subscription = h
        .client
        .subscribe(Rc::new(move |session: Option<&Session>| {
            noted.borrow_mut().push(session.is_some());
        }));
    let answer = futures::executor::block_on(h.client.call(me()));
    assert!(
        answer
            .unwrap_err()
            .is(aspen_client_api::ProblemCode::Unauthorized)
    );
    assert_eq!(h.client.session(), None);
    assert_eq!(*heard.borrow(), vec![false]);
}

#[test]
fn a_token_about_to_expire_is_refreshed_before_it_is_sent() {
    let h = harness(
        Some(session("old", "2027-01-15T08:00:30Z")),
        Rc::new(Solved(None)),
        |request| match path(request).as_str() {
            "/api/v1/auth/token-refresh" => json(
                200,
                serde_json::json!({ "sessionToken": "new", "sessionTokenExpires": LATER }),
            ),
            _ => json(200, serde_json::json!({})),
        },
    );
    futures::executor::block_on(h.client.call(me())).unwrap();
    let sent = h.script.sent.borrow();
    assert_eq!(sent.len(), 2);
    assert_eq!(header(&sent[1], "authorization"), Some("Bearer new"));
}

#[test]
fn a_read_refused_for_going_too_fast_waits_once_and_a_write_does_not() {
    let tries = Rc::new(Cell::new(0));
    let counted = Rc::clone(&tries);
    let h = harness(
        Some(session("t", LATER)),
        Rc::new(Solved(None)),
        move |_| {
            counted.set(counted.get() + 1);
            let mut refused = problem(429, "rateLimited");
            refused.headers.push(("Retry-After".into(), "2".into()));
            refused
        },
    );
    let read = futures::executor::block_on(h.client.call(me()));
    assert_eq!(read.unwrap_err().problem().unwrap().status, 429);
    assert_eq!(tries.get(), 2);
    // The two seconds asked for, spread by half as long again at the harness's `random` of 0.5.
    assert_eq!(*h.runtime.slept.borrow(), vec![Duration::from_secs(3)]);

    let mut write = me();
    write.method = Method::Post;
    let _ = futures::executor::block_on(h.client.call(write));
    assert_eq!(tries.get(), 3);
}

#[test]
fn a_requirement_the_deployment_names_flags_the_session() {
    let h = harness(Some(session("t", LATER)), Rc::new(Solved(None)), |_| {
        problem(403, "twoFactorEnrollmentRequired")
    });
    let _ = futures::executor::block_on(h.client.call(me()));
    assert!(h.client.session().unwrap().two_factor_enrollment_required);
    h.client.mark_enrolled();
    assert!(!h.client.session().unwrap().two_factor_enrollment_required);
}

/// A deployment that asks for a device credential, gives `bits`-bit challenges, and refuses
/// the first `stale` solutions as expired.
fn device_deployment(bits: i64, stale: u32) -> impl Fn(&Request) -> Response {
    let refused = Cell::new(0);
    move |request| match path(request).as_str() {
        "/api/v1/auth/device-challenges" => json(
            201,
            serde_json::json!({ "challenge": "AAEC", "difficulty": bits, "expiresAt": LATER }),
        ),
        "/api/v1/auth/device-credentials" if refused.get() < stale => {
            refused.set(refused.get() + 1);
            problem(400, "deviceChallengeInvalid")
        }
        "/api/v1/auth/device-credentials" => json(
            201,
            serde_json::json!({ "credential": "device", "expiresAt": LATER }),
        ),
        _ if header(request, DEVICE_HEADER) == Some("device") => {
            let mut answer = json(200, serde_json::json!({ "ok": true }));
            answer
                .headers
                .push(("Aspen-Device-Credential".into(), "renewed".into()));
            answer
        }
        _ => problem(401, "deviceCredentialRequired"),
    }
}

#[test]
fn requests_without_a_session_earn_one_credential_together() {
    let h = harness(None, Rc::new(Solved(Some(7))), device_deployment(8, 1));
    let (first, second) = futures::executor::block_on(futures::future::join(
        h.client.call(me()),
        h.client.call(me()),
    ));
    assert_eq!(first.unwrap()["ok"], true);
    assert_eq!(second.unwrap()["ok"], true);
    let sent = h.script.sent.borrow();
    let challenges = sent
        .iter()
        .filter(|request| path(request) == "/api/v1/auth/device-challenges")
        .count();
    // One earning for both, which asked again after its first solution came too late.
    assert_eq!(challenges, 2);
    let redeemed = sent
        .iter()
        .rfind(|request| path(request) == "/api/v1/auth/device-credentials")
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(redeemed.body.as_ref().unwrap()).unwrap();
    assert_eq!(body, serde_json::json!({ "challenge": "AAEC", "nonce": 7 }));
    let before = sent.len();
    drop(sent);
    // The renewal an answer carried is what the next request presents.
    let _ = futures::executor::block_on(h.client.call(me()));
    let sent = h.script.sent.borrow();
    assert_eq!(header(&sent[before], DEVICE_HEADER), Some("renewed"));
}

/// Answers the first request sent only once `heard` resolves, though it was answered at once.
struct FirstHeardLate {
    script: ScriptedTransport,
    heard: RefCell<Option<oneshot::Receiver<()>>>,
}

impl Transport for FirstHeardLate {
    fn send(&self, request: Request) -> LocalBoxFuture<'static, Result<Response, Unanswered>> {
        let answer = self.script.send(request);
        let heard = self.heard.borrow_mut().take();
        async move {
            let answer = answer.await;
            if let Some(heard) = heard {
                heard.await.unwrap();
            }
            answer
        }
        .boxed_local()
    }

    fn put_file(&self, put: FilePut) -> LocalBoxFuture<'static, Result<u16, Unanswered>> {
        self.script.put_file(put)
    }
}

/// Sends two requests at once, both refused, the first of them heard only once the second has
/// been answered after all; how many requests went to `path_asked` in the end.
fn asked_when_a_refusal_is_heard_late(
    held: Option<Session>,
    path_asked: &str,
    respond: impl Fn(&Request) -> Response + 'static,
) -> usize {
    let (hear, heard) = oneshot::channel();
    let h = harness_over(
        held,
        Rc::new(Solved(Some(7))),
        Script::new(respond),
        |script| FirstHeardLate {
            script: ScriptedTransport(script),
            heard: RefCell::new(Some(heard)),
        },
        MemoryDeviceCredentialStore::default(),
    );
    let (late, soon) =
        futures::executor::block_on(futures::future::join(h.client.call(me()), async {
            let answer = h.client.call(me()).await;
            hear.send(()).unwrap();
            answer
        }));
    assert_eq!(late.unwrap()["ok"], true);
    assert_eq!(soon.unwrap()["ok"], true);
    let sent = h.script.sent.borrow();
    sent.iter()
        .filter(|request| path(request) == path_asked)
        .count()
}

#[test]
fn a_call_that_asks_for_the_device_earns_its_credential_before_it_is_sent() {
    let h = harness(None, Rc::new(Solved(Some(7))), device_deployment(8, 0));
    let (first, second) = futures::executor::block_on(futures::future::join(
        h.client.call(me().asking_device()),
        h.client.call(me().asking_device()),
    ));
    assert_eq!(first.unwrap()["ok"], true);
    assert_eq!(second.unwrap()["ok"], true);
    let sent = h.script.sent.borrow();
    assert_eq!(
        sent.iter().map(path).collect::<Vec<_>>(),
        [
            "/api/v1/auth/device-challenges",
            "/api/v1/auth/device-credentials",
            "/api/v1/users/@me",
            "/api/v1/users/@me",
        ]
    );
    assert_eq!(header(&sent[2], DEVICE_HEADER), Some("device"));
    assert_eq!(header(&sent[3], DEVICE_HEADER), Some("device"));
}

#[test]
fn a_call_that_asks_for_the_device_is_not_sent_when_no_credential_can_be_earned() {
    let sent_me = |h: &Harness| {
        h.script
            .paths()
            .iter()
            .any(|sent| sent == "/api/v1/users/@me")
    };
    let h = harness(None, Rc::new(Solved(Some(1))), device_deployment(29, 0));
    let refused = futures::executor::block_on(h.client.call(me().asking_device())).unwrap_err();
    assert_eq!(
        refused,
        Error::PuzzleRefused {
            server: ORIGIN.into(),
            refusal: PuzzleRefusal::TooHard { bits: 29 },
        }
    );
    assert!(!sent_me(&h));
    // A deployment refusing to give a challenge is answered for the call, which it would refuse.
    let h = harness(None, Rc::new(Solved(Some(1))), |_| {
        problem(503, "serverBusy")
    });
    let busy = futures::executor::block_on(h.client.call(me().asking_device())).unwrap_err();
    assert_eq!(busy.problem().map(|problem| problem.status), Some(503));
    assert!(!sent_me(&h));
}

#[test]
fn reads_of_the_profile_at_once_are_one_and_a_recent_answer_is_taken_until_its_age() {
    let fails = Rc::new(Cell::new(false));
    let failing = Rc::clone(&fails);
    let h = harness(None, Rc::new(Solved(None)), move |request| {
        if failing.get() {
            return problem(503, "serverBusy");
        }
        match path(request).as_str() {
            "/api/v1/deployment" => json(
                200,
                serde_json::json!({
                    "displayName": "Gardeners", "icon": null, "webClientUrl": ORIGIN,
                    "limits": aspen_wire::limits::LIMITS,
                }),
            ),
            _ => problem(404, "notFound"),
        }
    });
    let asked = || {
        h.script
            .paths()
            .iter()
            .filter(|sent| *sent == "/api/v1/deployment")
            .count()
    };
    let (first, second) = futures::executor::block_on(futures::future::join(
        h.client.deployment_profile(),
        h.client.deployment_profile(),
    ));
    assert!(first.is_ok() && second.is_ok());
    assert_eq!(asked(), 1);
    let age = Duration::from_secs(30);
    h.runtime.now.set(h.runtime.now.get() + 29_999);
    assert!(futures::executor::block_on(h.client.recent_deployment_profile(age)).is_ok());
    assert_eq!(asked(), 1);
    h.runtime.now.set(h.runtime.now.get() + 1);
    assert!(futures::executor::block_on(h.client.recent_deployment_profile(age)).is_ok());
    assert_eq!(asked(), 2);
    // No age takes any answer, however recent.
    assert!(
        futures::executor::block_on(h.client.recent_deployment_profile(Duration::ZERO)).is_ok()
    );
    assert_eq!(asked(), 3);
    // A failed read keeps the last answer, which ages as before.
    fails.set(true);
    assert!(futures::executor::block_on(h.client.deployment_profile()).is_err());
    assert!(futures::executor::block_on(h.client.recent_deployment_profile(age)).is_ok());
    assert_eq!(asked(), 4);
}

#[test]
fn a_refusal_heard_after_a_credential_was_earned_solves_no_second_puzzle() {
    let deployment = device_deployment(8, 0);
    let asked = asked_when_a_refusal_is_heard_late(
        None,
        "/api/v1/auth/device-challenges",
        move |request| match header(request, DEVICE_HEADER) {
            Some(_) => json(200, serde_json::json!({ "ok": true })),
            None => deployment(request),
        },
    );
    assert_eq!(asked, 1);
}

#[test]
fn a_refusal_heard_after_the_session_was_refreshed_refreshes_no_second_time() {
    let asked = asked_when_a_refusal_is_heard_late(
        Some(session("old", LATER)),
        "/api/v1/auth/token-refresh",
        |request| match path(request).as_str() {
            "/api/v1/auth/token-refresh" => json(
                200,
                serde_json::json!({ "sessionToken": "new", "sessionTokenExpires": LATER }),
            ),
            _ if header(request, "authorization") == Some("Bearer new") => {
                json(200, serde_json::json!({ "ok": true }))
            }
            _ => problem(401, "unauthorized"),
        },
    );
    assert_eq!(asked, 1);
}

#[test]
fn a_puzzle_too_hard_or_too_slow_is_refused() {
    let h = harness(None, Rc::new(Solved(Some(1))), device_deployment(29, 0));
    let refused = futures::executor::block_on(h.client.call(me())).unwrap_err();
    assert_eq!(
        refused,
        Error::PuzzleRefused {
            server: ORIGIN.into(),
            refusal: PuzzleRefusal::TooHard { bits: 29 },
        }
    );

    struct Never;
    impl PuzzleSolver for Never {
        fn solve(&self, _: Vec<u8>, _: u8) -> LocalBoxFuture<'static, Option<u64>> {
            futures::future::pending().boxed_local()
        }
    }
    let h = harness(None, Rc::new(Never), device_deployment(8, 0));
    let refused = futures::executor::block_on(h.client.call(me())).unwrap_err();
    assert!(matches!(
        refused,
        Error::PuzzleRefused {
            refusal: PuzzleRefusal::TooSlow,
            ..
        }
    ));
    assert_eq!(*h.runtime.slept.borrow(), vec![PUZZLE_TIME_LIMIT]);
}

#[test]
fn the_sliced_solver_finds_what_the_server_checks() {
    let runtime: Rc<dyn Runtime> = TestRuntime::new(0, 0.5);
    let nonce = futures::executor::block_on(SlicedSolver(runtime).solve(b"c".to_vec(), 12));
    assert_eq!(nonce, Some(aspen_limits::puzzle::solve(b"c", 12)));
    // Split across threads, the first answer found may lie in any thread's range.
    let nonce = futures::executor::block_on(ThreadSolver.solve(b"c".to_vec(), 12)).unwrap();
    assert!(aspen_limits::puzzle::work(b"c", nonce) >= 12);
}

#[test]
fn the_nonces_are_split_among_threads_as_the_typescript_client_splits_them() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../spec/device_puzzle_range_vectors.json"
    ))
    .unwrap();
    for vector in vectors["vectors"].as_array().unwrap() {
        let parts = vector["parts"].as_u64().unwrap() as usize;
        let ranges: Vec<(u64, u64)> = vector["ranges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|range| {
                (
                    range["from"].as_u64().unwrap(),
                    range["to"].as_u64().unwrap(),
                )
            })
            .collect();
        let split: Vec<(u64, u64)> = device::puzzle_ranges(parts)
            .into_iter()
            .map(|range| (range.start, range.end))
            .collect();
        assert_eq!(split, ranges, "{parts} parts");
    }
}

#[test]
fn a_puzzle_takes_a_thread_a_core_up_to_eight() {
    use device::puzzle_thread_count;
    assert_eq!(puzzle_thread_count(None), 1);
    assert_eq!(puzzle_thread_count(Some(0)), 1);
    assert_eq!(puzzle_thread_count(Some(3)), 3);
    assert_eq!(puzzle_thread_count(Some(8)), 8);
    assert_eq!(puzzle_thread_count(Some(32)), 8);
}

#[test]
fn a_stored_clock_offset_is_trusted_within_thirty_days() {
    let store = MemoryClockOffsetStore::default();
    store.save(CLOCK_OFFSET_MAX_MS + 1);
    let clock = ServerClock::new(Some(Box::new(store)));
    assert_eq!(clock.offset_ms(), 0);
    assert!(!clock.restored());

    let store = MemoryClockOffsetStore::default();
    store.save(-5_000);
    let clock = ServerClock::new(Some(Box::new(store)));
    assert_eq!(clock.offset_ms(), -5_000);
    assert!(clock.restored() && !clock.heard());
    clock.note(Some("2027-01-15T08:00:10Z"), 1_800_000_000_000);
    assert_eq!(clock.offset_ms(), 10_000);
    assert!(clock.heard() && !clock.restored());
    clock.note(Some("yesterday"), 1_800_000_000_000);
    assert_eq!(clock.offset_ms(), 0);
}

#[test]
fn a_stored_session_reads_as_the_typescript_client_wrote_it() {
    let written = r#"{"userId":"0190f0a0-0000-7000-8000-000000000001","refreshToken":"r","sessionToken":"s","sessionTokenExpires":"2030-01-01T00:00:00Z","twoFactorEnrollmentRequired":true}"#;
    let read: Session = serde_json::from_str(written).unwrap();
    assert!(read.two_factor_enrollment_required && !read.email_verification_required);
    assert_eq!(serde_json::to_string(&read).unwrap(), written);
}

#[test]
fn a_typed_address_becomes_an_origin() {
    let normal = |input: &str, loopback: bool| normalize_server_url(input, loopback);
    assert_eq!(
        normal(" chat.example.org/some/path ", false).as_deref(),
        Ok("https://chat.example.org")
    );
    assert_eq!(
        normal("HTTPS://Chat.Example.org:8443/", false).as_deref(),
        Ok("https://chat.example.org:8443")
    );
    assert_eq!(
        normal("http://chat.example.org", true),
        Err(ServerAddressError::Insecure)
    );
    assert_eq!(
        normal("http://localhost:8000", true).as_deref(),
        Ok("http://localhost:8000")
    );
    assert_eq!(
        normal("localhost:8000", false).as_deref(),
        Ok("https://localhost:8000")
    );
    assert_eq!(
        normal("ftp://example.org", false),
        Err(ServerAddressError::Invalid)
    );
    assert_eq!(normal("", false), Err(ServerAddressError::Invalid));
    assert_eq!(normal("exa mple", false), Err(ServerAddressError::Invalid));
}

#[test]
fn a_failure_says_what_went_wrong_in_the_deployments_words_or_names_its_host() {
    crate::i18n::show(crate::i18n::resolve("en", &[]));
    let unreachable = Error::Unreachable {
        server: "https://chat.example.org:8443".into(),
        cause: "refused".into(),
    };
    assert_eq!(
        failure_text(&unreachable, "https://chat.example.org:8443"),
        "chat.example.org:8443 couldn't be reached. Check your connection, then try again."
    );
    let puzzle = Error::PuzzleRefused {
        server: "https://chat.example.org".into(),
        refusal: PuzzleRefusal::TooHard { bits: 40 },
    };
    assert_eq!(
        failure_text(&puzzle, "https://chat.example.org"),
        "chat.example.org couldn't be reached. Check your connection, then try again."
    );
    let refusal = Problem::read(
        br#"{"code":"rateLimited","title":"Too many requests","detail":"Slow down, then try again in a minute.","status":429}"#,
    )
    .unwrap();
    assert_eq!(
        failure_text(&Error::Problem(refusal), "https://chat.example.org"),
        "Slow down, then try again in a minute."
    );
    let untold =
        Problem::read(br#"{"code":"rateLimited","title":"Too many requests","status":429}"#)
            .unwrap();
    assert_eq!(
        failure_text(&Error::Problem(untold), "https://chat.example.org"),
        "Too many requests"
    );
}

/// Every answer told apart by its kind, of a kind a newer deployment added: signing in says why it
/// stopped, and a device's code goes on being shown.
#[test]
fn a_step_of_signing_in_this_build_does_not_know_is_said_to_be_one() {
    crate::i18n::show(crate::i18n::resolve("en", &[]));
    let h = harness_holding_device(Rc::new(Solved(None)), |request| {
        json(
            200,
            match path(request).as_str() {
                "/api/v1/auth/device-links/l1/claim" => {
                    serde_json::json!({ "status": "somethingNewer", "more": 1 })
                }
                "/api/v1/auth/passkey-ceremonies" => serde_json::json!({
                    "id": "c1", "purpose": "signIn", "expiresAt": LATER,
                    "options": { "publicKey": {} },
                }),
                // A provider's sign-in whose own answer is the one unknown.
                "/api/v1/auth/identity-provider-flows/nested/claim" => {
                    serde_json::json!({ "outcome": "signedIn", "status": "somethingNewer" })
                }
                "/api/v1/auth/login" => {
                    serde_json::json!({ "status": "somethingNewer", "ticket": "t" })
                }
                _ => serde_json::json!({ "outcome": "somethingNewer" }),
            },
        )
    });
    let authenticator = FakeAuthenticator {
        asked: RefCell::default(),
        answer: Ok(Some(Default::default())),
    };
    let client = &h.client;
    let refusals = futures::executor::block_on(async {
        [
            client.login("ada", "secret").await.err(),
            client
                .run_passkey_in_page(PasskeyRequest::sign_in(), &authenticator)
                .await
                .err(),
            client.claim_provider_flow("f1", "v", "c").await.err(),
            client.claim_provider_flow("nested", "v", "c").await.err(),
        ]
    });
    for refusal in refusals {
        let refusal = refusal.expect("a kind this build lacks was taken for one it knows");
        assert!(matches!(refusal, Error::Unrecognized { .. }), "{refusal}");
        let said = failure_text(&refusal, ORIGIN);
        assert_eq!(said, crate::i18n::tr::newer_answer("chat.example.org"));
    }
    assert!(client.session().is_none());
    let claimed =
        futures::executor::block_on(client.claim_device_link("l1", "v", None, None)).unwrap();
    assert!(matches!(claimed, DeviceLinkClaimed::Waiting));
}

#[test]
fn callers_at_once_share_one_read_of_the_profile_and_later_ones_read_again() {
    let h = harness(None, Rc::new(Solved(None)), |_| {
        json(
            200,
            serde_json::json!({
                "displayName": "Gardeners",
                "icon": null,
                "webClientUrl": ORIGIN,
                "limits": aspen_wire::limits::LIMITS,
            }),
        )
    });
    let (first, second) = futures::executor::block_on(futures::future::join(
        h.client.deployment_profile(),
        h.client.deployment_profile(),
    ));
    assert_eq!(first.unwrap().display_name.as_deref(), Some("Gardeners"));
    assert_eq!(second.unwrap().display_name.as_deref(), Some("Gardeners"));
    assert_eq!(h.script.paths(), vec!["/api/v1/deployment"]);
    assert_eq!(h.client.known_limits(), Some(aspen_wire::limits::LIMITS));
    futures::executor::block_on(h.client.deployment_profile()).unwrap();
    assert_eq!(h.script.paths().len(), 2);
}

/// An icon's picture is where the profile's template puts it, and from a deployment whose
/// profile predates the template, nowhere.
#[test]
fn an_icons_picture_is_where_the_profiles_template_puts_it() {
    let icon: aspen_wire::IconId =
        serde_json::from_value(serde_json::json!("1c0e1c0e-1c0e-71c0-81c0-0000000c0001")).unwrap();
    for (template, expected) in [
        (
            Some("https://media.example.org/icons/{id}"),
            Some("https://media.example.org/icons/1c0e1c0e-1c0e-71c0-81c0-0000000c0001"),
        ),
        (None, None),
    ] {
        let h = harness(None, Rc::new(Solved(None)), move |_| {
            let mut profile = serde_json::json!({
                "displayName": "Gardeners", "icon": null, "webClientUrl": ORIGIN,
                "limits": aspen_wire::limits::LIMITS,
            });
            if let Some(template) = template {
                profile["iconUrlTemplate"] = template.into();
            }
            json(200, profile)
        });
        assert_eq!(h.client.icon_url(icon), None, "before the profile is read");
        futures::executor::block_on(h.client.deployment_profile()).unwrap();
        assert_eq!(h.client.icon_url(icon).as_deref(), expected);
    }
}

/// A deployment whose profile predates `limits` is held to this build's own, and read as one
/// that states them.
#[test]
fn a_profile_without_limits_is_held_to_the_builds_own() {
    let h = harness(None, Rc::new(Solved(None)), |_| {
        json(
            200,
            serde_json::json!({"displayName": "Alpha", "icon": null, "webClientUrl": ORIGIN}),
        )
    });
    let profile = futures::executor::block_on(h.client.deployment_profile()).unwrap();
    assert_eq!(profile.display_name.as_deref(), Some("Alpha"));
    assert_eq!(super::limits_of(&profile), aspen_wire::limits::LIMITS);
    assert_eq!(h.client.known_limits(), Some(aspen_wire::limits::LIMITS));
}

#[test]
fn a_host_is_named_with_its_port() {
    assert_eq!(
        host_of("https://chat.example.org:8443"),
        "chat.example.org:8443"
    );
    assert_eq!(host_of("https://chat.example.org:443/"), "chat.example.org");
    assert_eq!(host_of("http://[::1]:8000"), "[::1]:8000");
    assert_eq!(host_of("not an address"), "not an address");
}

fn route(method: &str, path: &str) -> PluginRouteCall {
    PluginRouteCall {
        method: method.into(),
        path: path.into(),
        query: None,
        body: None,
        content_type: None,
    }
}

#[test]
fn a_plugin_s_route_is_called_as_the_user_and_its_answer_handed_back_as_it_came() {
    let h = harness(Some(session("old", LATER)), Rc::new(Solved(None)), |_| {
        problem(401, "unauthorized")
    });
    let answer = futures::executor::block_on(h.client.plugin_route(
        "chess",
        PluginRouteCall {
            query: Some("a=1&b=%20".into()),
            body: Some("{\"move\":\"e4\"}".into()),
            ..route("POST", "/games/one two/")
        },
    ))
    .unwrap();
    assert_eq!(answer.status, 401);
    assert_eq!(answer.content_type.as_deref(), Some("application/json"));
    assert!(answer.body.contains("unauthorized"));
    // The plugin's 401 neither refreshed nor signed out the session.
    let sent = h.script.sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].url,
        "https://chat.example.org/api/v1/plugins/chess/routes/games/one%20two?a=1&b=%20"
    );
    assert_eq!(sent[0].method, Method::Post);
    assert_eq!(header(&sent[0], "authorization"), Some("Bearer old"));
    assert_eq!(header(&sent[0], "content-type"), Some("application/json"));
    assert_eq!(sent[0].body.as_deref(), Some(&b"{\"move\":\"e4\"}"[..]));
    drop(sent);
    assert_eq!(h.client.session().unwrap().session_token, "old");
}

#[test]
fn a_route_beyond_the_plugin_s_own_or_an_unknown_method_is_not_sent() {
    let h = harness(Some(session("old", LATER)), Rc::new(Solved(None)), |_| {
        json(200, serde_json::json!({}))
    });
    for call in [
        route("GET", "../../users/@me"),
        route("GET", "games/./x"),
        route("HEAD", "games"),
        route("get", "games"),
    ] {
        let answer = futures::executor::block_on(h.client.plugin_route("chess", call)).unwrap();
        assert_eq!(answer.status, 400);
    }
    assert!(h.script.sent.borrow().is_empty());
    // A name with a slash stays one segment.
    futures::executor::block_on(h.client.plugin_route("a/b", route("GET", "x"))).unwrap();
    assert_eq!(
        h.script.sent.borrow()[0].url,
        "https://chat.example.org/api/v1/plugins/a%2Fb/routes/x"
    );
}

#[test]
fn failures_that_pass_are_no_answer_408_429_and_5xx() {
    for (status, passes) in [
        (400, false),
        (401, false),
        (403, false),
        (404, false),
        (407, false),
        (408, true),
        (409, false),
        (429, true),
        (499, false),
        (500, true),
        (503, true),
        (599, true),
    ] {
        assert_eq!(super::status_passes(status), passes, "{status}");
        assert_eq!(Error::Status(status).passes(), passes, "{status}");
    }
    let unanswered = Error::Unreachable {
        server: ORIGIN.into(),
        cause: "reset".into(),
    };
    assert!(unanswered.passes());
}

#[test]
fn backoff_grows_from_its_base_to_its_cap_and_spreads_over_its_window() {
    let (base, cap) = (Duration::from_secs(30), Duration::from_secs(600));
    assert_eq!(super::backoff(base, cap, 0, 1.0), base);
    assert_eq!(super::backoff(base, cap, 2, 1.0), Duration::from_secs(120));
    assert_eq!(super::backoff(base, cap, 9, 1.0), cap);
    assert_eq!(super::backoff(base, cap, u32::MAX, 1.0), cap);
    assert_eq!(super::backoff(base, cap, 1, 0.25), Duration::from_secs(15));
    assert_eq!(super::backoff(base, cap, 1, 0.0), Duration::ZERO);
}

/// Answers a ceremony as a browser's authenticator would, saying what it was asked.
struct FakeAuthenticator {
    asked: RefCell<Vec<(aspen_client_api::PasskeyPurpose, serde_json::Value)>>,
    answer: Result<Option<serde_json::Map<String, serde_json::Value>>, String>,
}

impl Authenticator for FakeAuthenticator {
    fn hostname(&self) -> String {
        "chat.example.org".into()
    }

    fn run(
        &self,
        purpose: aspen_client_api::PasskeyPurpose,
        public_key: serde_json::Value,
    ) -> futures::future::LocalBoxFuture<
        'static,
        Result<Option<serde_json::Map<String, serde_json::Value>>, String>,
    > {
        self.asked.borrow_mut().push((purpose, public_key));
        futures::future::ready(self.answer.clone()).boxed_local()
    }
}

fn ceremony_deployment(request: &Request) -> Response {
    match path(request).as_str() {
        "/api/v1/auth/passkey-ceremonies" => json(
            200,
            serde_json::json!({
                "id": "c1",
                "purpose": "signIn",
                "expiresAt": LATER,
                "options": { "publicKey": { "rpId": "chat.example.org", "challenge": "AAEC" } },
            }),
        ),
        "/api/v1/auth/passkey-ceremonies/c1/credential" => json(
            200,
            serde_json::json!({
                "outcome": "signedIn",
                "userId": "0190f0a0-0000-7000-8000-000000000001",
                "refreshToken": "refresh",
                "sessionToken": "made",
                "sessionTokenExpires": LATER,
                "twoFactorEnrollmentRequired": false,
            }),
        ),
        _ => problem(404, "notFound"),
    }
}

#[test]
fn a_ceremony_in_the_page_hands_the_browser_its_options_and_completes_with_its_credential() {
    let h = harness_holding_device(Rc::new(Solved(None)), ceremony_deployment);
    let mut credential = serde_json::Map::new();
    credential.insert("id".into(), "cred".into());
    let authenticator = FakeAuthenticator {
        asked: RefCell::default(),
        answer: Ok(Some(credential)),
    };
    let outcome = futures::executor::block_on(
        h.client
            .run_passkey_in_page(PasskeyRequest::sign_in(), &authenticator),
    )
    .unwrap();
    assert!(matches!(outcome, Some(PasskeyOutcome::SignedIn)));
    assert_eq!(
        authenticator.asked.borrow().as_slice(),
        &[(
            aspen_client_api::PasskeyPurpose::SignIn,
            serde_json::json!({ "rpId": "chat.example.org", "challenge": "AAEC" })
        )]
    );
    assert_eq!(h.client.session().unwrap().session_token, "made");
    let sent = h.script.sent.borrow();
    let completed = sent
        .iter()
        .find(|request| path(request) == "/api/v1/auth/passkey-ceremonies/c1/credential")
        .expect("the ceremony was completed");
    let body: serde_json::Value =
        serde_json::from_slice(completed.body.as_deref().unwrap()).unwrap();
    assert_eq!(body, serde_json::json!({ "credential": { "id": "cred" } }));
}

#[test]
fn a_ceremony_dismissed_in_the_page_completes_nothing_and_a_refusal_says_why() {
    for (answer, refused) in [
        (Ok(None), false),
        (Err("SecurityError: no".to_owned()), true),
    ] {
        let h = harness_holding_device(Rc::new(Solved(None)), ceremony_deployment);
        let authenticator = FakeAuthenticator {
            asked: RefCell::default(),
            answer,
        };
        let outcome = futures::executor::block_on(
            h.client
                .run_passkey_in_page(PasskeyRequest::sign_in(), &authenticator),
        );
        match outcome {
            Ok(None) => assert!(!refused),
            Err(Error::Browser(said)) => {
                assert!(refused);
                assert_eq!(failure_text(&Error::Browser(said.clone()), ORIGIN), said);
            }
            other => panic!("{other:?}"),
        }
        assert!(h.client.session().is_none());
        assert!(
            !h.script
                .paths()
                .iter()
                .any(|path| path.ends_with("/credential"))
        );
    }
}

/// A tab's storage, listing what it holds.
#[derive(Default)]
struct Tab(MemoryStorage, RefCell<Vec<String>>);

impl Storage for Tab {
    fn get(&self, key: &str) -> Option<String> {
        self.0.get(key)
    }

    fn set(&self, key: &str, value: &str) {
        let mut keys = self.1.borrow_mut();
        if !keys.iter().any(|held| held == key) {
            keys.push(key.to_owned());
        }
        self.0.set(key, value);
    }

    fn remove(&self, key: &str) {
        self.1.borrow_mut().retain(|held| held != key);
        self.0.remove(key);
    }
}

impl TabStorage for Tab {
    fn keys(&self) -> Vec<String> {
        self.1.borrow().clone()
    }
}

#[test]
fn a_started_flow_is_taken_once_and_one_long_abandoned_is_dropped() {
    let tab = Tab::default();
    let flow = |started_at: i64| StartedFlow {
        verifier: "v".into(),
        purpose: aspen_client_api::IdentityProviderPurpose::SignIn,
        provider_name: "Example".into(),
        return_path: "/invite/abc".into(),
        started_at,
    };
    assert!(keep_flow(&tab, "old", &flow(0)));
    assert!(keep_flow(&tab, "recent", &flow(FLOW_KEPT_MS)));
    tab.set(&format!("{FLOW_KEY}broken"), "not json");
    tab.set("aspen.other", "kept");
    assert!(keep_flow(&tab, "new", &flow(FLOW_KEPT_MS + 1)));
    assert_eq!(tab.get(&format!("{FLOW_KEY}old")), None);
    assert_eq!(tab.get(&format!("{FLOW_KEY}broken")), None);
    assert_eq!(tab.get("aspen.other").as_deref(), Some("kept"));
    // Kept as the TypeScript client keeps it.
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&tab.get(&format!("{FLOW_KEY}new")).unwrap())
            .unwrap(),
        serde_json::json!({
            "verifier": "v",
            "purpose": "signIn",
            "providerName": "Example",
            "returnPath": "/invite/abc",
            "startedAt": FLOW_KEPT_MS + 1,
        })
    );
    assert_eq!(take_flow(&tab, "recent"), Some(flow(FLOW_KEPT_MS)));
    assert_eq!(take_flow(&tab, "recent"), None);
    assert_eq!(take_flow(&tab, "elsewhere"), None);
}

/// A session store the test reads after a client has taken it.
#[derive(Clone, Default)]
struct SharedSessions(Rc<MemorySessionStore>);

impl SessionStore for SharedSessions {
    fn load(&self) -> Option<Session> {
        self.0.load()
    }

    fn save(&self, session: &Session) {
        self.0.save(session);
    }

    fn clear(&self) {
        self.0.clear();
    }
}

/// A client of `base_url` over `sessions`, every request answered `{}`.
fn client_over(
    base_url: &str,
    sessions: &SharedSessions,
    unrecorded_session: UnrecordedSession,
) -> (Client, Rc<Script>) {
    let script = Script::new(|_| json(200, serde_json::json!({})));
    let client = Client::new(ClientOptions {
        base_url: base_url.into(),
        loopback_plain_text: false,
        transport: Rc::new(ScriptedTransport(Rc::clone(&script))),
        runtime: TestRuntime::new(1_800_000_000_000, 0.5) as Rc<dyn Runtime>,
        sessions: Box::new(sessions.clone()),
        unrecorded_session,
        devices: Box::new(MemoryDeviceCredentialStore::default()),
        clock: None,
        solver: Rc::new(Solved(None)),
    })
    .unwrap();
    (client, script)
}

#[test]
fn a_session_another_deployment_issued_is_forgotten_and_never_sent() {
    let sessions = SharedSessions::default();
    sessions.save(&Session {
        server: Some("https://elsewhere.example.org".into()),
        ..session("theirs", LATER)
    });
    let (client, script) = client_over(ORIGIN, &sessions, UnrecordedSession::Adopt);
    assert_eq!(client.session(), None);
    assert_eq!(sessions.load(), None);
    futures::executor::block_on(client.call(me())).unwrap();
    assert_eq!(header(&script.sent.borrow()[0], "authorization"), None);
}

#[test]
fn every_session_kept_records_its_deployment() {
    let sessions = SharedSessions::default();
    let (client, script) = client_over(
        "https://Chat.Example.org:443/",
        &sessions,
        UnrecordedSession::Forget,
    );
    let kept = client.adopt(session("made", LATER));
    assert_eq!(kept.server.as_deref(), Some(ORIGIN));
    assert_eq!(client.session(), Some(kept.clone()));
    assert_eq!(sessions.load(), Some(kept));
    futures::executor::block_on(client.call(me())).unwrap();
    assert_eq!(
        header(&script.sent.borrow()[0], "authorization"),
        Some("Bearer made")
    );
}

#[test]
fn a_session_recording_no_deployment_is_adopted_or_forgotten_as_told() {
    let adopting = SharedSessions::default();
    adopting.save(&session("kept", LATER));
    let (adopted, _) = client_over(ORIGIN, &adopting, UnrecordedSession::Adopt);
    let recorded = Session {
        server: Some(ORIGIN.into()),
        ..session("kept", LATER)
    };
    assert_eq!(adopted.session(), Some(recorded.clone()));
    assert_eq!(adopting.load(), Some(recorded));

    let forgetting = SharedSessions::default();
    forgetting.save(&session("kept", LATER));
    let (forgot, _) = client_over(ORIGIN, &forgetting, UnrecordedSession::Forget);
    assert_eq!(forgot.session(), None);
    assert_eq!(forgetting.load(), None);
}

#[test]
fn a_read_of_a_sign_in_code_waits_only_with_what_it_heard() {
    use aspen_client_api::DeviceLinkStatus;
    let h = harness_holding_device(Rc::new(Solved(None)), |_| {
        json(200, serde_json::json!({ "status": "waiting" }))
    });
    let query = |request: &Request| -> Vec<(String, String)> {
        url::Url::parse(&request.url)
            .unwrap()
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect()
    };
    futures::executor::block_on(async {
        h.client.device_link_progress("l1", None).await.unwrap();
        h.client
            .device_link_progress("l1", Some(DeviceLinkStatus::Scanned))
            .await
            .unwrap();
        h.client
            .claim_device_link("l1", "v", None, Some(DeviceLinkStatus::Waiting))
            .await
            .unwrap();
    });
    let sent = h.script.sent.borrow();
    let most = aspen_wire::device_link::MOST_WAIT_SECONDS.to_string();
    assert!(query(&sent[0]).is_empty(), "asked at once");
    assert_eq!(
        query(&sent[1]),
        [
            ("wait".to_owned(), most.clone()),
            ("status".to_owned(), "scanned".to_owned())
        ]
    );
    assert_eq!(
        query(&sent[2]),
        [
            ("wait".to_owned(), most),
            ("status".to_owned(), "waiting".to_owned())
        ]
    );
}
