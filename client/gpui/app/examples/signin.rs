//! Drives every way into an account headlessly against a running deployment, checking what the
//! deployment holds and saving a PNG of each screen:
//! `cargo run -p aspen_gpui --example signin -- http://localhost:19700 <directory>`.
//!
//! - Creating an account with an email address and the newsletter, where the deployment requires
//!   a second factor and a verified address: the enrollment screen replaces the app until an
//!   authenticator is set up and its recovery codes dismissed, then the verification screen until
//!   the mailed code is typed.
//! - Sign-in and security, and a sign-in code typed on this signed-in device for another, and
//!   this device's code typed on another, each confirmed here, the code shown spaced apart as the
//!   TypeScript client's is (`tracking-widest`).
//! - Signing in with the password and an authenticator code; resetting the password by email,
//!   which ends every sign-in and removes the recent authenticator, then signing in with it.
//! - A signed-out device's code, approved from another device, signing it in.
//! - A passkey's hand-off to the browser and its return, backed out of; a sign-in code's link
//!   naming another deployment, which asks before moving there.
//!
//! The deployment's settings are changed with its operator command, named by `ASPEN_UL`,
//! `ASPEN_UL_DATA`, and `ASPEN_UL_RUNTIME` (an Ultra Lite deployment's); its mail is read from
//! Mailpit's API at `MAILPIT` (`http://127.0.0.1:8025` by default). It must allow registration
//! without an invite, send mail, and offer passkeys, which takes a `public_url` at localhost. A
//! development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::{EmailAccount, Method, operations};
use aspen_client_core::device_link::normalize_user_code;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{
    DeviceLinkClaimed, LoginOutcome, MemoryStorage, Request, Transport, me,
};
use aspen_client_io::{Io, Profile};
use aspen_gpui::handoff::BrowserStandIn;
use aspen_gpui::settings::Section;
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use support::drive::{
    Kept, answer_yes, click, click_label, find_with_role, linger, open, open_app_link, press,
    reveal, save, type_into,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let mail = support::mail::Mail::from_env(&io);
    let mut cx = support::drive::app();
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let seen = opened.clone();
    cx.update(|cx| {
        cx.set_global(BrowserStandIn(Rc::new(move |page: &str| {
            seen.borrow_mut().push(page.to_owned())
        })))
    });

    settings(&[
        ("--require-two-factor", "true"),
        ("--email-verification-required", "true"),
        ("--newsletter-enabled", "true"),
        ("--registration-invite-required", "false"),
    ]);
    let name = format!("signin{}", fastrand::u32(..));
    let address = format!("{name}@example.test");
    let first = signed_out_window(&mut cx, &io, &origin);
    // The child safety notice ends the sign-in form and the create-account form alike.
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::age_gate::child_safety())
            .is_some()
    });
    save(&mut cx, first, &directory, "sign-in");

    // Creating the account.
    tap(&mut cx, first, &tr::create_account());
    // The address is asked for once the deployment's email policy is read.
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::confirm_password_label())
            .is_some()
            && window
                .try_find_by_label(&tr::email::address_label())
                .is_some()
    });
    fill(&mut cx, first, &tr::username_label(), &name);
    fill(&mut cx, first, &tr::email::address_label(), &address);
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::email::newsletter_subscribe())
            .is_some()
    });
    tap(&mut cx, first, &tr::email::newsletter_subscribe());
    fill(&mut cx, first, &tr::password_label(), support::PASSWORD);
    fill(
        &mut cx,
        first,
        &tr::confirm_password_label(),
        support::PASSWORD,
    );
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::age_gate::child_safety())
            .is_some()
    });
    save(&mut cx, first, &directory, "register");
    click_button(&mut cx, first, &tr::register());

    // The deployment requires a second factor, so the enrollment screen shows in the app's place.
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::security::enrollment_heading())
            .is_some()
    });
    linger(&mut cx, first, Duration::from_secs(1));
    save(&mut cx, first, &directory, "enrollment");
    click_button(&mut cx, first, &tr::security::set_up());
    let secret = settle_for(&mut cx, first, |window| {
        by_id(window, "security-totp-secret").and_then(|secret| secret.label().map(str::to_owned))
    });
    save(&mut cx, first, &directory, "enrollment-authenticator");
    let (code, used_step) = totp(&secret, None);
    fill(&mut cx, first, &tr::security::confirm_code_label(), &code);
    typed_spaced(&mut cx, first, &tr::security::confirm_code_label(), &code);
    click_button(&mut cx, first, &tr::security::turn_on());
    let recovery: Vec<String> = settle_for(&mut cx, first, |window| {
        let codes: Vec<String> = window
            .elements()
            .into_iter()
            .filter(|element| named(element, "recovery-code"))
            .filter_map(|code| code.label().map(str::to_owned))
            .collect();
        (codes.len() > 1).then_some(codes)
    });
    linger(&mut cx, first, Duration::from_millis(500));
    save(&mut cx, first, &directory, "recovery-codes");
    tap(&mut cx, first, &tr::security::saved_them());

    // Then the verification screen, until the mailed code is typed.
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::email::gate_heading())
            .is_some()
    });
    linger(&mut cx, first, Duration::from_secs(1));
    save(&mut cx, first, &directory, "verification");
    let code = mail.code(&address, 6);
    fill(&mut cx, first, &tr::email::code_label(), &code);
    typed_spaced(&mut cx, first, &tr::email::code_label(), &code);
    click_button(&mut cx, first, &tr::email::verify());
    wait(&mut cx, first, |window| {
        window.try_find_by_label(&tr::settings::title()).is_some()
    });
    linger(&mut cx, first, Duration::from_secs(1));
    save(&mut cx, first, &directory, "app-after-gates");

    // What the deployment holds: the second factor is asked for, the address is verified, and
    // the newsletter taken.
    settings(&[
        ("--require-two-factor", "false"),
        ("--email-verification-required", "false"),
    ]);
    let reader = support::client(&io, &origin);
    match block_on(reader.login(&name, support::PASSWORD)).expect("signing in to check") {
        LoginOutcome::SecondFactorRequired { ticket, .. } => {
            block_on(reader.complete_second_factor(
                &ticket,
                aspen_client_api::TypedSecondFactor::RecoveryCode,
                &recovery[0],
            ))
            .expect("a recovery code finishing the sign-in");
        }
        LoginOutcome::SignedIn(_) => panic!("the account signs in without its second factor"),
    }
    let email: EmailAccount =
        block_on(reader.call(operations::get_email(&me()))).expect("reading the address");
    assert!(email.verified, "the address is verified");
    assert!(email.newsletter, "the newsletter is taken");
    let security = block_on(reader.security_settings()).expect("reading the security settings");
    assert!(
        security.totp && security.two_factor_enabled,
        "the authenticator is on"
    );
    println!("the account has its authenticator, its address verified");

    // Sign-in and security, from Settings.
    tap(&mut cx, first, &tr::settings::title());
    support::drive::show_section(&mut cx, first, Section::Account);
    tap(&mut cx, first, &tr::security::open());
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::device_link::type_instead())
            .is_some()
    });
    linger(&mut cx, first, Duration::from_secs(1));
    save(&mut cx, first, &directory, "security");

    // Another device shows a code asking for a sign-in; it is typed here and confirmed.
    let phone = support::client(&io, &origin);
    let (link, verifier) =
        block_on(phone.start_device_link("Driver phone")).expect("the other device's code");
    let verifier = verifier.expect("a signed-out device's code has a verifier");
    tap(&mut cx, first, &tr::device_link::type_instead());
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::device_link::type_field())
            .is_some()
    });
    fill(
        &mut cx,
        first,
        &tr::device_link::type_field(),
        &link.code.clone().expect("a user code").to_lowercase(),
    );
    save(&mut cx, first, &directory, "device-link-typed");
    press(&mut cx, first, "enter");
    wait(&mut cx, first, |window| {
        window
            .try_find_by_label(&tr::device_link::approve())
            .is_some()
    });
    linger(&mut cx, first, Duration::from_millis(500));
    save(&mut cx, first, &directory, "device-link-confirm");
    tap(&mut cx, first, &tr::device_link::approve());
    wait(&mut cx, first, |window| {
        by_id(window, "device-link-approved").is_some()
    });
    save(&mut cx, first, &directory, "device-link-approved");
    // A typed code could have been read off a stranger's screen, so the device that showed it
    // names the account and its person confirms it before it is signed in.
    let account = match block_on(phone.claim_device_link(&link.id, &verifier, None, None)) {
        Ok(DeviceLinkClaimed::ConfirmAccount(account)) => account,
        other => panic!("the other device is asked to confirm the account, not {other:?}"),
    };
    assert_eq!(account.user_name, name, "the account offered is this one");
    assert!(
        matches!(
            block_on(phone.claim_device_link(&link.id, &verifier, Some(account.user_id), None)),
            Ok(DeviceLinkClaimed::SignedIn)
        ),
        "the other device is signed in once it confirms the account"
    );
    assert!(
        phone.session().is_some(),
        "the other device holds a session"
    );
    tap(&mut cx, first, &tr::device_link::done());
    println!("a code typed here signed another device in");

    // This device's code, offering the account, typed on another device and confirmed here.
    linger(&mut cx, first, Duration::from_millis(500));
    tap(&mut cx, first, &tr::device_link::offer());
    let user_code = settle_for(&mut cx, first, |window| {
        by_id(window, "device-link-user-code").and_then(|code| code.label().map(str::to_owned))
    });
    linger(&mut cx, first, Duration::from_millis(500));
    save(&mut cx, first, &directory, "device-link-offer");
    spaced_apart(&mut cx, first, &user_code);
    let tablet = support::client(&io, &origin);
    let typed = normalize_user_code(&user_code).expect("the code shown reads as a code");
    let taken = block_on(tablet.enter_device_link_code(&typed, "Driver tablet"))
        .expect("typing the offered code");
    let verifier = taken
        .verifier
        .expect("a signed-out device taking an offer has a verifier");
    wait(&mut cx, first, |window| {
        by_id(window, "device-link-scanned").is_some()
    });
    linger(&mut cx, first, Duration::from_millis(500));
    save(&mut cx, first, &directory, "device-link-scanned");
    tap(&mut cx, first, &tr::device_link::approve());
    settle_for(&mut cx, first, |_| {
        match block_on(tablet.claim_device_link(&taken.id, &verifier, None, None)) {
            Ok(DeviceLinkClaimed::SignedIn) => Some(()),
            Ok(_) => None,
            Err(error) => panic!("claiming the offered code: {error}"),
        }
    });
    println!("this device's code signed another device in");
    press(&mut cx, first, "escape");
    wait(&mut cx, first, |window| {
        by_id(window, "device-link-user-code").is_none()
            && window
                .try_find_by_label(&tr::security::change_password())
                .is_some()
    });

    // A password typed into Sign-in and security and not saved is asked about before closing,
    // and keeping it keeps it.
    tap(&mut cx, first, &tr::security::change_password());
    fill(&mut cx, first, &tr::security::new_password(), "half typed");
    press(&mut cx, first, "escape");
    wait(&mut cx, first, |window| {
        window.try_find_by_label(&tr::unsaved::discard()).is_some()
    });
    save(&mut cx, first, &directory, "security-unsaved");
    press(&mut cx, first, "escape");
    wait(&mut cx, first, |window| {
        window.try_find_by_label(&tr::unsaved::discard()).is_none()
            && window
                .try_find_by_label(&tr::security::new_password())
                .is_some()
    });
    press(&mut cx, first, "escape");
    wait(&mut cx, first, |window| {
        window.try_find_by_label(&tr::unsaved::discard()).is_some()
    });
    tap(&mut cx, first, &tr::unsaved::discard());
    wait(&mut cx, first, |window| {
        window.try_find_by_label(&tr::unsaved::discard()).is_none()
            && window
                .try_find_by_label(&tr::security::change_password())
                .is_none()
    });
    println!("closing Sign-in and security with a password typed asked first");

    // Signing in on a second device with the password and an authenticator code.
    let second = signed_out_window(&mut cx, &io, &origin);
    fill(&mut cx, second, &tr::username_label(), &name);
    fill(&mut cx, second, &tr::password_label(), support::PASSWORD);
    press(&mut cx, second, "enter");
    wait(&mut cx, second, |window| {
        window
            .try_find_by_label(&tr::two_factor::totp_label())
            .is_some()
    });
    save(&mut cx, second, &directory, "second-factor");
    let (code, _) = totp(&secret, Some(used_step));
    fill(&mut cx, second, &tr::two_factor::totp_label(), &code);
    press(&mut cx, second, "enter");
    wait(&mut cx, second, |window| {
        window.try_find_by_label(&tr::settings::title()).is_some()
    });
    save(&mut cx, second, &directory, "signed-in-with-authenticator");
    println!("the password and an authenticator code signed in");

    // Resetting the password by email, on a third device. It ends every sign-in, and removes the
    // second factors added in the last week, as whoever holds the mailbox may have added them.
    let resetting = signed_out_window(&mut cx, &io, &origin);
    tap(&mut cx, resetting, &tr::email::forgot_password());
    wait(&mut cx, resetting, |window| {
        window
            .try_find_by_label(&tr::email::reset_heading())
            .is_some()
    });
    fill(&mut cx, resetting, &tr::username_label(), &name);
    save(&mut cx, resetting, &directory, "reset-username");
    press(&mut cx, resetting, "enter");
    wait(&mut cx, resetting, |window| {
        window
            .try_find_by_label(&tr::email::reset_send_code())
            .is_some()
    });
    fill(&mut cx, resetting, &tr::email::address_label(), &address);
    save(&mut cx, resetting, &directory, "reset-address");
    press(&mut cx, resetting, "enter");
    wait(&mut cx, resetting, |window| {
        window
            .try_find_by_label(&tr::email::reset_finish())
            .is_some()
    });
    let code = mail.code(&address, 8);
    let new_password = "a new and longer passphrase";
    fill(&mut cx, resetting, &tr::email::code_label(), &code);
    fill(
        &mut cx,
        resetting,
        &tr::email::reset_new_password(),
        new_password,
    );
    fill(
        &mut cx,
        resetting,
        &tr::confirm_password_label(),
        new_password,
    );
    save(&mut cx, resetting, &directory, "reset-code");
    tap(&mut cx, resetting, &tr::email::reset_finish());
    wait(&mut cx, resetting, |window| {
        window.try_find_by_label(&tr::email::reset_done()).is_some()
    });
    save(&mut cx, resetting, &directory, "reset-done");
    for signed_in in [first, second] {
        wait(&mut cx, signed_in, |window| {
            by_id(window, "login-heading").is_some()
        });
    }
    println!("the reset ended every other sign-in");

    fill(&mut cx, resetting, &tr::username_label(), &name);
    fill(&mut cx, resetting, &tr::password_label(), new_password);
    press(&mut cx, resetting, "enter");
    wait(&mut cx, resetting, |window| {
        window.try_find_by_label(&tr::settings::title()).is_some()
    });
    save(&mut cx, resetting, &directory, "signed-in-after-reset");
    println!("the new password signed in, the authenticator the reset removed not asked for");

    // A signed-out device's code, approved from a device signed in.
    let requesting = signed_out_window(&mut cx, &io, &origin);
    tap(&mut cx, requesting, &tr::device_link::request());
    let user_code = settle_for(&mut cx, requesting, |window| {
        by_id(window, "device-link-user-code").and_then(|code| code.label().map(str::to_owned))
    });
    linger(&mut cx, requesting, Duration::from_millis(500));
    save(&mut cx, requesting, &directory, "device-link-request");
    let typed = normalize_user_code(&user_code).expect("the code shown reads as a code");
    // The reset ended every sign-in, so the approving device signs in afresh.
    let approver = support::client(&io, &origin);
    assert!(
        matches!(
            block_on(approver.login(&name, new_password)).expect("signing in to approve"),
            LoginOutcome::SignedIn(_)
        ),
        "the reset removed the account's recent second factors"
    );
    let taken = block_on(approver.enter_device_link_code(&typed, "Driver laptop"))
        .expect("typing the requesting code");
    block_on(approver.approve_device_link(&taken.id)).expect("approving the requesting code");
    // The code was typed, so whoever typed it may have guessed it: the account is confirmed here.
    wait(&mut cx, requesting, |window| {
        window
            .try_find_by_label(&tr::device_link::accept_account())
            .is_some()
    });
    save(
        &mut cx,
        requesting,
        &directory,
        "device-link-confirm-account",
    );
    tap(&mut cx, requesting, &tr::device_link::accept_account());
    wait(&mut cx, requesting, |window| {
        window.try_find_by_label(&tr::settings::title()).is_some()
    });
    save(&mut cx, requesting, &directory, "device-link-signed-in");
    println!("another device's approval signed this one in");

    // A passkey's hand-off: the browser is sent to the deployment's page, and backing out there
    // leaves the form as it was.
    // Passkeys are offered only where `public_url` is https or at localhost, so this driver
    // refuses a deployment without them rather than leaving their hand-off undriven.
    let methods =
        block_on(support::client(&io, &origin).call(operations::auth_methods(&Default::default())))
            .expect("reading the ways to sign in");
    assert!(
        methods.passkeys.is_some(),
        "the deployment offers no passkeys, so their hand-off cannot be driven: give it a \
         public_url at localhost or https"
    );
    let handing_off = signed_out_window(&mut cx, &io, &origin);
    // The ways to sign in are read apart from the form, which shows before they arrive.
    wait(&mut cx, handing_off, |window| {
        window
            .try_find_by_label(&tr::sign_in_with_passkey())
            .is_some()
    });
    opened.borrow_mut().clear();
    tap(&mut cx, handing_off, &tr::sign_in_with_passkey());
    let page = settle_for(&mut cx, handing_off, |_| opened.borrow().first().cloned());
    let page = url::Url::parse(&page).expect("the hand-off page parses");
    assert_eq!(
        page.path(),
        "/auth/passkey",
        "the deployment's passkey page"
    );
    let ceremony = page
        .fragment()
        .and_then(|fragment| fragment.strip_prefix("ceremony="))
        .expect("the page names its ceremony")
        .to_owned();
    save(&mut cx, handing_off, &directory, "passkey-waiting");
    let described =
        block_on(support::client(&io, &origin).call(operations::get_passkey_ceremony(&ceremony)))
            .expect("reading the ceremony as its page does");
    let mut back = url::Url::parse(&described.return_to.expect("a handed-off ceremony"))
        .expect("the return address parses");
    back.query_pairs_mut()
        .append_pair("ceremony", &ceremony)
        .append_pair("outcome", "cancelled");
    let answer = block_on(io.send(Request {
        method: Method::Get,
        url: back.into(),
        headers: Vec::new(),
        body: None,
    }))
    .expect("returning from the browser");
    // The return is answered by sending the browser on to the deployment's page saying the
    // ceremony is done, which `send` follows.
    assert_eq!(
        answer.status, 200,
        "the browser is sent on to the page saying it is done"
    );
    wait(&mut cx, handing_off, |window| {
        window
            .try_find_by_label(&tr::sign_in_with_passkey())
            .is_some()
    });
    save(&mut cx, handing_off, &directory, "passkey-backed-out");
    println!("a passkey's hand-off came back, backed out of, with nothing shown");

    // A sign-in code's link naming another deployment asks before moving there.
    open_app_link(
        &mut cx,
        handing_off,
        "aspen://app/device-link?server=https%3A%2F%2Felsewhere.example#AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-abcde",
    );
    wait(&mut cx, handing_off, |window| {
        window
            .try_find_by_label(&tr::device_link::switch_server("elsewhere.example"))
            .is_some()
    });
    save(&mut cx, handing_off, &directory, "device-link-switch");
    tap(&mut cx, handing_off, &tr::device_link::back());
    wait(&mut cx, handing_off, |window| {
        by_id(window, "login-heading").is_some()
    });
    println!("a code for another deployment asked before moving");
    println!("every way in was driven");
}

/// A fresh install's window, its age question answered and the deployment at `origin` chosen,
/// showing the sign-in form.
fn signed_out_window(cx: &mut HeadlessAppContext, io: &Io, origin: &str) -> AnyWindowHandle {
    let profile = Profile {
        storage: Rc::new(MemoryStorage::default()),
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    let window = open(cx, io, profile);
    answer_yes(cx, window);
    wait(cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    fill(cx, window, &tr::deployment_url_label(), origin);
    tap(cx, window, &tr::r#continue());
    wait(cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_some()
            && window.try_find_by_label(&tr::create_account()).is_some()
    });
    // The ways to sign in the deployment offers are read as the form opens.
    linger(cx, window, Duration::from_secs(1));
    window
}

/// Clicks the control labelled `label`, scrolled into the window first.
fn tap(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    reveal(cx, window, label);
    click_label(cx, window, label);
}

/// Types `text` into the field labelled `label`, scrolled into the window first.
fn fill(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    reveal(cx, window, label);
    type_into(cx, window, label, text);
}

/// Clicks the button labelled `label`, which a heading may share.
fn click_button(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    reveal(cx, window, label);
    cx.update_window(window, |_, window, cx| {
        let button = find_with_role(window, label, Role::Button);
        click(window, &button, cx);
    })
    .unwrap();
}

/// Fails unless `code`, typed into the field labelled `label`, takes the room `tracking-widest`
/// gives it, as the TypeScript client's one-time codes do: its ink on the screen is nearer its
/// width spaced, a tenth of the field's text (a medium field's, 1rem) after each character but the
/// last, than unspaced.
fn typed_spaced(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, code: &str) {
    wait(cx, window, |window| {
        window
            .find_all_by_label(label)
            .iter()
            .any(|field| field.value() == Some(code))
    });
    let (field, scale, spaced, unspaced) = cx
        .update_window(window, |_, window, cx| {
            // The caret, drawn past the last character while the field is focused and blinking,
            // would be measured as ink.
            window.blur(cx);
            let field = window
                .find_all_by_label(label)
                .into_iter()
                .find(|field| field.value() == Some(code))
                .expect("the field typed into")
                .bounds();
            let size = rems(1.).to_pixels(window.rem_size());
            let width = |letter: f32| {
                let run = TextRun {
                    len: code.len(),
                    font: aspen_gpui::fonts::code(cx),
                    spacing: RunSpacing {
                        letter,
                        ..RunSpacing::default()
                    },
                    ..TextRun::default()
                };
                window
                    .text_system()
                    .shape_line(code.to_owned().into(), size, &[run], None)
                    .width
            };
            let trailing = size * 0.1;
            (
                field,
                window.scale_factor(),
                f32::from(width(0.1) - trailing),
                f32::from(width(0.)),
            )
        })
        .unwrap();
    cx.run_until_parked();
    let shot = cx.capture_screenshot(window).unwrap();
    // The field's bounds are its line of text, whose first character starts at its left: only
    // the right is drawn in from, to take the ground there.
    let device = |at: Pixels| (f32::from(at) * scale) as u32;
    let edge = (3. * scale) as u32;
    let (left, right) = (
        device(field.left()),
        (device(field.right()) - edge).min(shot.width()),
    );
    let (top, bottom) = (
        device(field.top()) + edge,
        (device(field.bottom()) - edge).min(shot.height()),
    );
    let ground = shot.get_pixel(right - 1, (top + bottom) / 2).0;
    let columns: Vec<u32> = (left..right)
        .filter(|&x| {
            (top..bottom).any(|y| {
                let pixel = shot.get_pixel(x, y).0;
                (0..3).any(|c| pixel[c].abs_diff(ground[c]) > 64)
            })
        })
        .collect();
    let ink = (columns[columns.len() - 1] - columns[0] + 1) as f32 / scale;
    println!("{label}: {code:?} drawn {ink}px wide, {spaced}px spaced, {unspaced}px unspaced");
    assert!(
        (ink - spaced).abs() < (ink - unspaced).abs(),
        "{code:?} in {label:?} is drawn {ink}px wide, nearer {unspaced}px unspaced than \
         {spaced}px spaced"
    );
}

/// Fails unless the device link's code shown, `code`, takes the room `tracking-widest` gives it: a
/// tenth of its size after each character, in the code font at `text-2xl`, semibold.
fn spaced_apart(cx: &mut HeadlessAppContext, window: AnyWindowHandle, code: &str) {
    cx.update_window(window, |_, window, cx| {
        let shown = by_id(window, "device-link-user-code")
            .expect("the code shown")
            .bounds()
            .size
            .width;
        let size = rems(1.5).to_pixels(window.rem_size());
        let mut font = aspen_gpui::fonts::code(cx);
        font.weight = FontWeight::SEMIBOLD;
        let width = |letter: f32| {
            let run = TextRun {
                len: code.len(),
                font: font.clone(),
                spacing: RunSpacing {
                    letter,
                    ..RunSpacing::default()
                },
                ..TextRun::default()
            };
            window
                .text_system()
                .shape_line(code.to_owned().into(), size, &[run], None)
                .width
        };
        let (spaced, unspaced) = (width(0.1), width(0.));
        println!("the code shown: {shown:?} wide, {spaced:?} spaced, {unspaced:?} unspaced");
        assert!(
            (shown - spaced).abs() < px(1.),
            "the code shown is {shown:?} wide, not {spaced:?} as spaced ({unspaced:?} unspaced)"
        );
    })
    .unwrap();
}

/// The first element whose id is `id`.
fn by_id(window: &Window, id: &str) -> Option<ElementSnapshot> {
    window
        .elements()
        .into_iter()
        .find(|element| named(element, id))
}

/// Whether `element`'s own id is `id`, alone or numbered.
fn named(element: &ElementSnapshot, id: &str) -> bool {
    element.path().last().is_some_and(|last| match last {
        ElementId::Name(name) | ElementId::NamedInteger(name, _) => name.as_ref() == id,
        _ => false,
    })
}

/// Where the screens are saved, and the one a wait gave up on.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Runs the app, real time passing, until `done` holds of a rendered frame, saving the screen as
/// `stuck` before failing when it does not within a minute. The app's clock is moved on by the
/// time that passed, as a headless app's timers fire only when it is: a code's countdown and
/// every poll of a sign-in code run on them.
fn wait(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    let mut passed = started;
    loop {
        let now = Instant::now();
        cx.advance_clock(now - passed);
        passed = now;
        cx.run_until_parked();
        let ready = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .unwrap();
        if ready {
            return;
        }
        if started.elapsed() > Duration::from_secs(60) {
            save(cx, window, SCREENS.get().unwrap(), "stuck");
            panic!("the screen did not settle");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Runs the app until `found` finds something in a rendered frame, and returns it.
fn settle_for<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    mut found: impl FnMut(&mut Window) -> Option<T>,
) -> T {
    let mut kept = None;
    wait(cx, window, |window| {
        kept = found(window);
        kept.is_some()
    });
    kept.expect("settled on it")
}

/// Changes the deployment's settings with its operator command.
fn settings(changes: &[(&str, &str)]) {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let mut command = Command::new(var("ASPEN_UL"));
    command
        .arg("--data")
        .arg(var("ASPEN_UL_DATA"))
        .arg("--runtime")
        .arg(var("ASPEN_UL_RUNTIME"))
        .args(["settings", "set"]);
    for (flag, value) in changes {
        command.args([flag, value]);
    }
    let status = command.status().expect("running the operator command");
    assert!(status.success(), "changing the settings: {status}");
}

/// RFC 6238's code for `secret` (base32, grouped as shown) at the current 30-second step, after
/// `after` when given, since a deployment takes each step's code once.
fn totp(secret: &str, after: Option<u64>) -> (String, u64) {
    let key: String = secret.chars().filter(|c| !c.is_whitespace()).collect();
    let key = data_encoding::BASE32_NOPAD
        .decode(key.trim_end_matches('=').as_bytes())
        .expect("the secret is base32");
    let step = loop {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            / 30;
        if after.is_none_or(|after| now > after) {
            break now;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let mac = hmac_sha1(&key, &step.to_be_bytes());
    let offset = usize::from(mac[19] & 0x0f);
    let value = u32::from_be_bytes(mac[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    (format!("{:06}", value % 1_000_000), step)
}

/// RFC 2104's HMAC over SHA-1.
fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..20].copy_from_slice(&Sha1::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.map(|key| key ^ byte);
    let inner = Sha1::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha1::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}
