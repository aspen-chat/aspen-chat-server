//! Drives the Administration Dashboard's newsletter, federation, and identity provider tabs
//! headlessly against a running deployment, as `dashboard2.rs` drives the rest, checking what
//! each change leaves on the deployment, leaving it as it was found, and saving a PNG of each
//! state: `cargo run -p aspen_gpui --example dashboard3 -- <origin> <directory> <operator command…>`,
//! where the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers an administrator, given the deployment's top role by `admin grant`. The newsletter:
//! a draft written, saved, its preview drawn, changed, mailed to the administrator alone (which
//! says it was sent, or why the deployment could not send it), and deleted; nothing is sent to
//! the subscribers. Federation: the tab's account of this deployment (its gates, when it has a
//! domain, or that it takes no part), then a deployment added through the API, under a name of
//! the drive's own ending `.invalid`, found by the directory's search, checked (which
//! says why it could not be reached), its note changed and cleared, its lists shown, and
//! forgotten. Identity providers: the addresses to register, one copied, and a provider whose
//! issuer cannot be reached refused, with nothing added. The deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this
//! machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations::{self, ListDeploymentsQuery};
use aspen_client_api::{FederatedDeployment, NewsletterPost};
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::admin::{
    Person, SCREENS, WINDOW, operator, press_role, press_within, request, searched, settle, shows,
};
use support::drive::{click, linger, save, sign_in_at, type_into, within};

/// Opens the dashboard from the rail.
fn open_dashboard(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    press_role(cx, window, &tr::admin::open(), Role::Link);
    shows(cx, window, &tr::admin::tabs());
}

/// Opens the tab named `label` from the dashboard's rail.
fn open_tab(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    press_role(cx, window, label, Role::Link);
}

/// Empties the text field labelled `label` inside `container` and types `text` into it.
fn retype(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    container: &str,
    text: &str,
) {
    press_within(cx, window, label, container);
    support::drive::press(cx, window, "secondary-a");
    support::drive::press(cx, window, "backspace");
    support::drive::input(cx, window, text);
}

/// Whether a dialog titled `heading` is open.
fn dialog_open(window: &Window, heading: &str) -> bool {
    window
        .find_all_by_label(heading)
        .iter()
        .any(|element| element.role() == Some(Role::Dialog))
}

/// Waits for the dialog titled `heading`, saves it as `screen`, then presses its confirming
/// button and waits for it to close, which it does once the deployment has done the work.
fn confirm(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    heading: &str,
    directory: &Path,
    screen: &str,
) {
    settle(cx, window, heading, |window| dialog_open(window, heading));
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, screen);
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_role(Role::Button)
            .into_iter()
            .find(|element| within(element, "confirm"))
            .expect("the confirmation's button");
        click(window, &button, cx);
    })
    .unwrap();
    settle(cx, window, "the confirmation closed", |window| {
        !dialog_open(window, heading)
    });
}

/// Waits until `held` holds of what the deployment answers, read again every tenth of a second.
fn until<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    read: impl Fn() -> T,
    held: impl Fn(&T) -> bool,
) -> T {
    for _ in 0..200 {
        let now = read();
        if held(&now) {
            return now;
        }
        linger(cx, window, Duration::from_millis(100));
    }
    panic!("the deployment never showed {what}");
}

/// How the drafts this drive writes begin.
const SUBJECT: &str = "Drive news from ";

/// The newsletter's posts, as the administrator reads them apart from the window.
fn posts(admin: &Person) -> Vec<NewsletterPost> {
    block_on(admin.client.call(operations::list_newsletter_posts()))
        .expect("reading the newsletter's posts")
        .data
}

/// A draft written, saved, changed, mailed to the administrator alone, and deleted.
fn newsletter(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    const EDITOR: &str = "admin-newsletter";
    // Drafts an earlier run left when it stopped partway, which only this drive names so.
    for post in posts(admin) {
        if post.sent_at.is_none() && post.subject.starts_with(SUBJECT) {
            block_on(
                admin
                    .client
                    .call(operations::delete_newsletter_post(&post.id)),
            )
            .expect("deleting an earlier run's draft");
        }
    }
    open_tab(cx, window, &tr::email::newsletter_title());
    let before: Vec<_> = posts(admin).into_iter().map(|post| post.id).collect();
    press_role(cx, window, &tr::email::new_post(), Role::Button);
    // Named after the administrator, so a run never meets one an earlier run left behind.
    let subject = format!("{SUBJECT}{}", admin.name);
    let body = "Hello from **the drive**, with a [link](https://aspen-chat.com).";
    retype(cx, window, &tr::email::post_subject(), EDITOR, &subject);
    retype(cx, window, &tr::email::post_body(), EDITOR, body);
    save(cx, window, directory, "newsletter-draft");
    press_within(cx, window, &tr::email::save_draft(), EDITOR);
    let held = until(
        cx,
        window,
        "the draft",
        || posts(admin),
        |held| held.iter().any(|post| !before.contains(&post.id)),
    );
    let mut new: Vec<_> = held
        .into_iter()
        .filter(|post| !before.contains(&post.id))
        .collect();
    assert_eq!(new.len(), 1, "one draft is saved");
    let draft = new.remove(0);
    assert_eq!(draft.subject, subject, "the draft takes the subject typed");
    assert_eq!(draft.body, body, "the draft takes the body typed");
    assert!(draft.sent_at.is_none(), "a saved draft is not sent");
    shows(cx, window, &tr::email::draft_saved());
    settle(cx, window, "the preview", |window| {
        window
            .find_all_by_label(&tr::email::preview())
            .iter()
            .any(|element| element.role() == Some(Role::Region))
    });
    // A driver starts no browser helper, and a mail has no address of its own to open elsewhere.
    settle(
        cx,
        window,
        "the preview's notice, offering no browser",
        |window| {
            !window
                .find_all_by_label(&tr::embed::unavailable_here())
                .is_empty()
                && window
                    .find_all_by_label(&tr::embed::open_in_browser())
                    .is_empty()
        },
    );
    save(cx, window, directory, "newsletter-saved");

    // The subject is changed.
    let changed = format!("{subject}, changed");
    retype(cx, window, &tr::email::post_subject(), EDITOR, &changed);
    shows(cx, window, &tr::email::save_first());
    press_within(cx, window, &tr::email::save_draft(), EDITOR);
    until(
        cx,
        window,
        "the changed subject",
        || posts(admin),
        |held| {
            held.iter()
                .any(|post| post.id == draft.id && post.subject == changed)
        },
    );
    shows(cx, window, &tr::email::draft_saved());

    // Mailed to the administrator alone: sent, or the deployment's reason it could not be.
    press_within(cx, window, &tr::email::send_test(), EDITOR);
    settle(cx, window, "the test's outcome", |window| {
        !window.find_all_by_label(&tr::email::test_sent()).is_empty()
            || window
                .find_all_by_role(Role::Alert)
                .iter()
                .any(|alert| within(alert, "admin-newsletter-failed"))
    });
    let refused = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Alert)
                .into_iter()
                .find(|alert| within(alert, "admin-newsletter-failed"))
                .and_then(|alert| alert.label().map(str::to_owned))
        })
        .unwrap();
    match &refused {
        Some(reason) => println!("the test was refused: {reason}"),
        None => println!("the test was sent"),
    }
    save(cx, window, directory, "newsletter-test");
    assert!(
        posts(admin)
            .iter()
            .any(|post| post.id == draft.id && post.sent_at.is_none()),
        "a test leaves the post a draft"
    );

    // Back to the list, where it is deleted, after asking.
    press_within(cx, window, &tr::email::back_to_posts(), EDITOR);
    settle(cx, window, "the draft in the list", |window| {
        window
            .find_all_by_role(Role::ListItem)
            .iter()
            .any(|item| item.label() == Some(changed.as_str()))
    });
    save(cx, window, directory, "newsletter-list");
    let row = format!("admin-newsletter-post-{}", draft.id.0);
    press_within(cx, window, &tr::email::delete_post(), &row);
    confirm(
        cx,
        window,
        &tr::email::delete_post_heading(),
        directory,
        "newsletter-delete",
    );
    until(
        cx,
        window,
        "the draft deleted",
        || posts(admin),
        |held| !held.iter().any(|post| post.id == draft.id),
    );
    settle(cx, window, "the draft gone from the list", |window| {
        !window
            .find_all_by_role(Role::ListItem)
            .iter()
            .any(|item| item.label() == Some(changed.as_str()))
    });
    let after: Vec<_> = posts(admin).into_iter().map(|post| post.id).collect();
    assert_eq!(after, before, "only the draft was removed");
}

/// The known deployment named `domain`, as the administrator reads it apart from the window.
fn known(admin: &Person, domain: &str) -> Option<FederatedDeployment> {
    block_on(
        admin
            .client
            .call(operations::list_deployments(&ListDeploymentsQuery {
                filter_name: Some(domain.to_owned()),
                offset: None,
                limit: Some(100),
            })),
    )
    .expect("reading the known deployments")
    .data
    .into_iter()
    .find(|deployment| deployment.domain.to_string() == domain)
}

/// Changes the note on the deployment in `row` to `note`, an empty one clearing it.
fn set_note(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    row: &str,
    domain: &str,
    button: &str,
    note: &str,
) {
    press_within(cx, window, button, row);
    let heading = tr::federation::note_heading(domain);
    settle(cx, window, &heading, |window| dialog_open(window, &heading));
    retype(
        cx,
        window,
        &tr::federation::note(),
        "federation-note-field",
        note,
    );
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_role(Role::Button)
            .into_iter()
            .find(|element| within(element, "federation-note-save"))
            .expect("the note's Save");
        click(window, &button, cx);
    })
    .unwrap();
    settle(cx, window, "the note's form closed", |window| {
        !dialog_open(window, &heading)
    });
}

/// The tab's account of this deployment, then a deployment added through the API: found,
/// checked, its note changed and cleared, its lists shown, and forgotten.
fn federation(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    open_tab(cx, window, &tr::federation::title());
    let overview = block_on(admin.client.call(operations::get_federation()))
        .expect("reading the federation overview");
    match &overview.domain {
        None => shows(cx, window, &tr::federation::not_federating()),
        Some(_) => shows(cx, window, &tr::federation::gates()),
    }
    save(cx, window, directory, "federation");

    // `.invalid` is never a deployment, so its check fails as one that cannot be found does.
    let id = admin.id.0.simple().to_string();
    let domain = format!("drive-{}.invalid", &id[id.len() - 12..]);
    let note = "Added by the drive";
    block_on(admin.client.call(operations::add_deployment(&request(
        serde_json::json!({ "domain": domain, "note": note }),
    ))))
    .expect("adding the deployment");
    let added = known(admin, &domain).expect("the deployment was added");
    assert_eq!(added.note.as_deref(), Some(note), "the note is kept");

    type_into(cx, window, &tr::federation::search(), &domain);
    searched(cx, window);
    let check = tr::federation::check_label(&domain);
    shows(cx, window, &check);
    save(cx, window, directory, "federation-found");

    press_role(cx, window, &check, Role::Button);
    let said = format!("federation-said-{domain}");
    settle(cx, window, "the check's outcome", |window| {
        window
            .find_all_by_role(Role::Status)
            .iter()
            .any(|status| within(status, &said))
    });
    save(cx, window, directory, "federation-checked");

    // Its note is changed, then cleared.
    let row = format!("admin-federation-deployments-row-{domain}");
    let changed = "Changed by the drive";
    set_note(
        cx,
        window,
        &row,
        &domain,
        &tr::federation::edit_note(),
        changed,
    );
    until(
        cx,
        window,
        "the changed note",
        || known(admin, &domain),
        |held| held.as_ref().and_then(|held| held.note.as_deref()) == Some(changed),
    );
    save(cx, window, directory, "federation-note");
    set_note(cx, window, &row, &domain, &tr::federation::edit_note(), "");
    until(
        cx,
        window,
        "the note cleared",
        || known(admin, &domain),
        |held| held.as_ref().is_some_and(|held| held.note.is_none()),
    );
    press_within(cx, window, &tr::federation::add_note(), &row);
    support::drive::press(cx, window, "escape");
    let heading = tr::federation::note_heading(&domain);
    settle(cx, window, "the note's form closed", |window| {
        !dialog_open(window, &heading)
    });

    // Its lists: those the gates read now, or that none is read.
    press_role(
        cx,
        window,
        &tr::federation::lists_label(&domain),
        Role::Button,
    );
    let heading = tr::federation::lists_heading(&domain);
    settle(cx, window, &heading, |window| dialog_open(window, &heading));
    if overview.lists_in_force.is_empty() {
        shows(cx, window, &tr::federation::no_lists_in_force());
    } else {
        shows(cx, window, &tr::federation::lists_hint());
    }
    save(cx, window, directory, "federation-lists");
    support::drive::press(cx, window, "escape");
    settle(cx, window, "the lists closed", |window| {
        !dialog_open(window, &heading)
    });

    // It is forgotten, after asking.
    press_role(
        cx,
        window,
        &tr::federation::forget_label(&domain),
        Role::Button,
    );
    confirm(
        cx,
        window,
        &tr::federation::forget_heading(&domain),
        directory,
        "federation-forget",
    );
    assert!(
        known(admin, &domain).is_none(),
        "the deployment is forgotten"
    );
    settle(
        cx,
        window,
        "the deployment gone from the directory",
        |window| window.find_all_by_label(&check).is_empty(),
    );
    save(cx, window, directory, "federation-forgotten");
}

/// The addresses to register, one copied, and a provider whose issuer cannot be reached
/// refused, with nothing added.
fn identity_providers(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    use tr::identity_providers::admin as a;
    const FORM: &str = "idp-add-form";
    open_tab(cx, window, &a::title());
    let read = || {
        block_on(admin.client.call(operations::list_providers()))
            .expect("reading the identity providers")
    };
    let before = read();
    shows(cx, window, &before.redirect_uri);
    shows(cx, window, &before.back_channel_logout_uri);
    save(cx, window, directory, "identity-providers");

    press_role(cx, window, &a::copy_label(a::redirect_uri()), Role::Button);
    // The button keeps its spoken name, as the TypeScript client's does; what it copied shows.
    linger(cx, window, Duration::from_millis(300));
    let held = cx
        .update(|cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .expect("nothing was copied");
    assert_eq!(held, before.redirect_uri, "the redirect URI is copied");

    if before.providers.len() as i64 >= before.max_providers {
        shows(cx, window, &a::at_most(before.max_providers));
        return;
    }
    retype(cx, window, &a::name(), FORM, "Drive Corp");
    retype(cx, window, &a::issuer(), FORM, "https://idp.invalid");
    retype(cx, window, &a::client_id(), FORM, "aspen");
    retype(cx, window, &a::client_secret(), FORM, "drive secret");
    save(cx, window, directory, "identity-provider-add");
    press_within(cx, window, &a::add(), FORM);
    let refusal = settle_for_label(cx, window, "the refusal", |alert| {
        alert.role() == Some(Role::Alert) && within(alert, "idp-add-failed")
    });
    save(cx, window, directory, "identity-provider-refused");
    // The deployment's detail says why, naming the issuer, and the form shows it, not a word
    // that only says something failed.
    assert!(
        refusal.contains("https://idp.invalid"),
        "the refusal does not name the issuer: {refusal}"
    );
    let after = read();
    assert_eq!(
        after.providers.len(),
        before.providers.len(),
        "a provider that cannot be reached is not added"
    );
}

/// Runs the app until an element `matches` is drawn with a label, and returns the label.
fn settle_for_label(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    matches: impl Fn(&ElementSnapshot) -> bool,
) -> String {
    let mut label = None;
    settle(cx, window, what, |window| {
        label = window
            .elements()
            .into_iter()
            .find(|element| matches(element))
            .and_then(|element| element.label().map(str::to_owned));
        label.is_some()
    });
    label.expect("settled on it")
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let command: Vec<String> = args.collect();
    assert!(!command.is_empty(), "the operator command");
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let admin = Person::new(&io, &origin);
    operator(&command, &["admin", "grant", &admin.name]);

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &admin.name, WINDOW);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    open_dashboard(&mut cx, window);
    newsletter(&mut cx, window, &admin, &directory);
    federation(&mut cx, window, &admin, &directory);
    identity_providers(&mut cx, window, &admin, &directory);
}
