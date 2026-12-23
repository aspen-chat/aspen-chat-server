//! Drives the rest of the Administration Dashboard headlessly against a running deployment, as
//! `dashboard.rs` drives its directories, reports, and moderation log, checking what each change
//! leaves on the deployment and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example dashboard2 -- <origin> <directory> <operator command…>`,
//! where the operator command runs the deployment's operator subcommands, as
//! `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers an administrator, given the deployment's top role by `admin grant` with the
//! moderation permissions `admin allow`s to it while it runs, and a member. The administrator's window opens
//! the dashboard and walks the overview's figures and growth charts (the crosshair by pointer and
//! by key, and the table of every value), then the fleet's health and its voice servers, adding
//! one, telling it to take no new calls, changing it, and removing it, the jobs preview, the file
//! transfer log, of anyone and of one person, a registration invite made and revoked, a
//! deployment role made, changed, and deleted, and the deployment's settings: its display name
//! saved and cleared, a document published, and policies changed, each left as it was found. The
//! deployment must allow registration without an invite. A development build only, since the
//! address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::{DocumentKind, PublishDocumentRequest, VoiceServer, operations};
use aspen_client_core::admin::deployment_permission_text;
use aspen_client_core::i18n::tr;
use aspen_client_io::Io;
use aspen_wire::deployment::DeploymentPermission;
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::Duration;
use support::admin::{
    MODERATION, Person, SCREENS, TopRole, WINDOW, content_scroller, open_dashboard, operator,
    press_role, press_within, settle, shows,
};
use support::drive::{click, linger, reveal_in, save, sign_in_at};

/// Opens the tab named `label` from the dashboard's rail.
fn open_tab(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    press_role(cx, window, label, Role::Link);
}

/// Moves the pointer over `element`'s point `x` of the way across and halfway down.
fn hover_at(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, x: f32) {
    cx.update_window(window, |_, window, cx| {
        let element = window.find_by_label(label);
        let bounds = element.bounds();
        let position = point(
            bounds.origin.x + bounds.size.width * x,
            bounds.origin.y + bounds.size.height / 2.,
        );
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
    })
    .unwrap();
}

/// The overview: its figures, the growth charts, the crosshair under the pointer and from the
/// keys, a range chosen, and the table of every value.
fn overview(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    open_tab(cx, window, &tr::admin::overview());
    let users_chart = tr::admin::chart_label(tr::admin::users(), tr::admin::ranges::three_months());
    shows(cx, window, &users_chart);
    // Every figure has arrived: the registration figure names its policy.
    settle(cx, window, "the registration figure", |window| {
        window.find_all_by_role(Role::Group).iter().any(|group| {
            group.label().is_some_and(|label| {
                label.starts_with(&tr::admin::registration())
                    && label.contains(&tr::admin::open_registration())
            })
        })
    });
    save(cx, window, directory, "overview");

    hover_at(cx, window, &users_chart, 0.6);
    settle(cx, window, "the crosshair's readout", |window| {
        !window.find_all_by_role(Role::Status).is_empty()
    });
    save(cx, window, directory, "overview-hover");

    // The keys move the crosshair from the latest step.
    hover_at(cx, window, &tr::admin::growth(), 0.01);
    cx.update_window(window, |_, window, cx| {
        let chart = window.find_by_label(&users_chart);
        support::drive::click(window, &chart, cx);
    })
    .unwrap();
    support::drive::press(cx, window, "home");
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "overview-keys");

    press_role(cx, window, &tr::admin::ranges::all_time(), Role::Button);
    shows(
        cx,
        window,
        &tr::admin::chart_label(tr::admin::users(), tr::admin::ranges::all_time()),
    );
    press_role(cx, window, &tr::admin::show_table(), Role::Button);
    shows(cx, window, &tr::admin::show_charts());
    settle(cx, window, "the growth table", |window| {
        window
            .find_all_by_role(Role::Table)
            .iter()
            .any(|table| table.label() == Some(tr::admin::growth().as_str()))
    });
    save(cx, window, directory, "overview-table");
    press_role(cx, window, &tr::admin::show_charts(), Role::Button);
}

/// The voice servers the deployment holds, as the administrator reads them apart from the window.
fn voice_servers(admin: &Person) -> Vec<VoiceServer> {
    block_on(admin.client.call(operations::list_voice_servers()))
        .expect("reading the voice servers")
        .data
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

/// The Markdown in the field `label` inside `container`, whose first line is `first`, is drawn a
/// size down in the code font (`font-mono text-sm`), as the TypeScript client's is: the first
/// line's ink on the screen is nearer its width shaped at `text-sm` than at the size of the text
/// around it.
fn markdown_a_size_down(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    container: &str,
    first: &str,
) {
    let (field, scale, rem, small, around) = cx
        .update_window(window, |_, window, cx| {
            let field = window
                .find_all_by_label(label)
                .into_iter()
                .find(|element| {
                    support::drive::within(element, container)
                        && element
                            .value()
                            .is_some_and(|value| value.starts_with(first))
                })
                .expect("the Markdown's field")
                .bounds();
            let width = |size: Pixels| {
                let run = TextRun {
                    len: first.len(),
                    font: aspen_gpui::fonts::code(cx),
                    color: black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                    spacing: RunSpacing::default(),
                };
                f32::from(
                    window
                        .text_system()
                        .shape_line(first.to_owned().into(), size, &[run], None)
                        .width,
                )
            };
            let rem = window.rem_size();
            let (small, around) = (width(rems(0.875).to_pixels(rem)), width(rem));
            (field, window.scale_factor(), f32::from(rem), small, around)
        })
        .unwrap();
    let shot = cx.capture_screenshot(window).unwrap();
    // Inside the field's edge, which may be its frame's border, and on the window.
    let device = |at: Pixels| (f32::from(at) * scale) as u32;
    let edge = (3. * scale) as u32;
    let (left, right) = (device(field.left()) + edge, device(field.right()) - edge);
    let (top, bottom) = (
        device(field.top()) + edge,
        (device(field.bottom()) - edge).min(shot.height()),
    );
    let right = right.min(shot.width());
    let ground = shot.get_pixel(right - 1, top).0;
    let inked = |x: u32, y: u32| {
        let pixel = shot.get_pixel(x, y).0;
        (0..3).any(|c| pixel[c].abs_diff(ground[c]) > 64)
    };
    let line_top = (top..bottom)
        .find(|&y| (left..right).any(|x| inked(x, y)))
        .expect("the Markdown drawn");
    // A rem reaches below the first line's ink and stops short of the next line drawn, which is
    // past an empty one.
    let line = line_top..line_top + (scale * rem) as u32;
    let columns: Vec<u32> = (left..right)
        .filter(|&x| line.clone().any(|y| inked(x, y)))
        .collect();
    let ink = (columns[columns.len() - 1] - columns[0] + 1) as f32 / scale;
    assert!(
        (ink - small).abs() < (ink - around).abs(),
        "{first:?} is drawn {ink}px wide, nearer the {around}px of the text around it than the \
         {small}px of a size down"
    );
}

/// The fleet: its health (the API servers, the voice servers, the database's latency, and NATS's
/// memory), then a voice server added, set to take no new calls, changed, and removed, checking
/// what the deployment holds after each.
fn fleet(cx: &mut HeadlessAppContext, window: AnyWindowHandle, admin: &Person, directory: &Path) {
    open_tab(cx, window, &tr::admin::fleet());
    // The API server this deployment runs has reported, and the latency has been read.
    settle(cx, window, "the API server's status", |window| {
        !window.find_all_by_label(&tr::admin::healthy()).is_empty()
            || !window.find_all_by_label(&tr::admin::failing()).is_empty()
    });
    let queries = tr::admin::chart_label(
        tr::admin::latency_queries(),
        tr::admin::latency_ranges::one_hour(),
    );
    settle(cx, window, "the database's latency", |window| {
        !window.find_all_by_label(&queries).is_empty()
            || !window
                .find_all_by_label(&tr::admin::latency_none())
                .is_empty()
    });
    save(cx, window, directory, "fleet");
    let charted = cx
        .update_window(window, |_, window, _| {
            !window.find_all_by_label(&queries).is_empty()
        })
        .unwrap();
    if charted {
        reveal_in(cx, window, &queries, content_scroller);
        hover_at(cx, window, &queries, 0.95);
        settle(cx, window, "the latency's readout", |window| {
            !window.find_all_by_role(Role::Status).is_empty()
        });
    } else {
        reveal_in(cx, window, &tr::admin::latency_none(), content_scroller);
    }
    save(cx, window, directory, "fleet-latency");
    press_role(
        cx,
        window,
        &tr::admin::latency_ranges::one_day(),
        Role::Button,
    );
    shows(
        cx,
        window,
        &tr::admin::chart_label(
            tr::admin::latency_queries(),
            tr::admin::latency_ranges::one_day(),
        ),
    );
    reveal_in(cx, window, &tr::admin::nats_streams(), content_scroller);
    save(cx, window, directory, "fleet-nats");

    // A voice server added shows how to set it up at once.
    let before: Vec<_> = voice_servers(admin)
        .into_iter()
        .map(|server| server.id)
        .collect();
    reveal_in(
        cx,
        window,
        &tr::admin::voice_server_admin::add(),
        content_scroller,
    );
    press_role(
        cx,
        window,
        &tr::admin::voice_server_admin::add(),
        Role::Button,
    );
    // Named after the administrator, so a run never meets one an earlier run left behind.
    let name = format!("Voice of {}", admin.name);
    let name = name.as_str();
    retype(
        cx,
        window,
        &tr::admin::voice_server_admin::name(),
        "voice-add-form",
        name,
    );
    retype(
        cx,
        window,
        &tr::admin::voice_server_admin::url(),
        "voice-add-form",
        "https://voice-drive.example.test",
    );
    save(cx, window, directory, "voice-server-add");
    press_within(
        cx,
        window,
        &tr::admin::voice_server_admin::add(),
        "voice-add-form",
    );
    let mut waited = 0;
    let added = loop {
        let held = voice_servers(admin);
        if held.len() > before.len() {
            let mut new: Vec<VoiceServer> = held
                .into_iter()
                .filter(|server| !before.contains(&server.id))
                .collect();
            assert_eq!(new.len(), 1, "one voice server is added");
            break new.remove(0);
        }
        waited += 1;
        assert!(waited < 200, "the voice server was never added");
        linger(cx, window, Duration::from_millis(100));
    };
    assert_eq!(added.name, name, "the voice server takes the name typed");
    assert_eq!(
        added.capacity, 100,
        "a new voice server takes the default capacity"
    );
    assert!(added.enabled, "a new voice server takes new calls");
    let row = format!("voice-server-{}", added.id);
    let id_line = format!("id = \"{}\"", added.id.0);
    shows(cx, window, &id_line);
    reveal_in(cx, window, &id_line, content_scroller);
    save(cx, window, directory, "voice-server-setup");

    // It is told to take no new calls.
    press_within(cx, window, &tr::admin::voice_server_admin::enabled(), &row);
    let mut waited = 0;
    while voice_servers(admin)
        .iter()
        .any(|server| server.id == added.id && server.enabled)
    {
        waited += 1;
        assert!(waited < 200, "the voice server was never disabled");
        linger(cx, window, Duration::from_millis(100));
    }
    let disabled = format!(
        "{} · {}",
        tr::admin::voice_server_admin::capacity(100),
        tr::admin::voice_server_admin::disabled()
    );
    shows(cx, window, &disabled);

    // Its capacity is changed.
    press_within(cx, window, &tr::admin::voice_server_admin::edit(), &row);
    let form = format!("voice-edit-{}-form", added.id);
    retype(
        cx,
        window,
        &tr::admin::voice_server_admin::capacity_label(),
        &form,
        "250",
    );
    save(cx, window, directory, "voice-server-edit");
    press_within(cx, window, &tr::admin::voice_server_admin::save(), &form);
    let mut waited = 0;
    while !voice_servers(admin)
        .iter()
        .any(|server| server.id == added.id && server.capacity == 250)
    {
        waited += 1;
        assert!(waited < 200, "the capacity never changed");
        linger(cx, window, Duration::from_millis(100));
    }
    let changed = format!(
        "{} · {}",
        tr::admin::voice_server_admin::capacity(250),
        tr::admin::voice_server_admin::disabled()
    );
    shows(cx, window, &changed);
    save(cx, window, directory, "voice-server-changed");

    // It is removed, after asking.
    let row_button = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_label(&tr::admin::voice_server_admin::remove())
                .into_iter()
                .find(|element| support::drive::within(element, &row))
                .expect("the row's Remove")
                .bounds()
        })
        .unwrap();
    press_within(cx, window, &tr::admin::voice_server_admin::remove(), &row);
    let heading = tr::admin::voice_server_admin::remove_heading(name);
    settle(cx, window, &heading, |window| {
        window
            .find_all_by_label(&heading)
            .iter()
            .any(|element| element.role() == Some(Role::Dialog))
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "voice-server-remove");
    cx.update_window(window, |_, window, cx| {
        let button = window
            .find_all_by_label(&tr::admin::voice_server_admin::remove())
            .into_iter()
            .find(|element| {
                element.role() == Some(Role::Button)
                    && element.bounds() != row_button
                    && !support::drive::within(element, "admin-voice-servers-list")
            })
            .expect("the confirmation's button");
        click(window, &button, cx);
    })
    .unwrap();
    // The dialog closes once the deployment has removed it; a press elsewhere before then would
    // dismiss it instead.
    settle(cx, window, "the confirmation closed", |window| {
        !window
            .find_all_by_label(&heading)
            .iter()
            .any(|element| element.role() == Some(Role::Dialog))
    });
    settle(
        cx,
        window,
        "the voice server gone from the list",
        |window| {
            !window
                .find_all_by_role(Role::ListItem)
                .iter()
                .any(|item| item.label() == Some(name))
        },
    );
    assert!(
        !voice_servers(admin)
            .iter()
            .any(|server| server.id == added.id),
        "the voice server is removed"
    );
    assert_eq!(
        voice_servers(admin).len(),
        before.len(),
        "only it was removed"
    );
}

/// The jobs preview: its three lists, counted once the first read lands.
fn jobs(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    open_tab(cx, window, &tr::admin::jobs());
    let uncounted = tr::admin::jobs_running("…");
    shows(cx, window, &uncounted);
    settle(cx, window, "the jobs counted", |window| {
        window.find_all_by_label(&uncounted).is_empty()
    });
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "jobs");
}

/// The file transfer log, of anyone and then of the administrator, chosen by typing their name.
fn transfers(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    open_tab(cx, window, &tr::admin::file_transfers());
    let settled = |window: &mut Window| {
        !window
            .find_all_by_label(&tr::admin::no_file_transfers())
            .is_empty()
            || window
                .find_all_by_role(Role::Table)
                .iter()
                .any(|table| table.label() == Some(tr::admin::file_transfers().as_str()))
    };
    settle(cx, window, "the file transfer log", settled);
    save(cx, window, directory, "transfers");
    support::drive::type_into(cx, window, &tr::admin::file_transfers_of(), &admin.name);
    support::admin::searched(cx, window);
    press_role(cx, window, &admin.name, Role::ListBoxOption);
    settle(cx, window, "the log of the administrator", settled);
    linger(cx, window, Duration::from_millis(200));
    save(cx, window, directory, "transfers-of");
}

/// Waits, running the app, until `holds` is true of what the deployment answers, read apart from
/// the window by `read`.
fn until<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    read: impl Fn() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    for _ in 0..200 {
        let now = read();
        if holds(&now) {
            return now;
        }
        linger(cx, window, Duration::from_millis(100));
    }
    panic!("{what} never happened");
}

/// Registration invites: one made with a note, two uses, and a day to run, whose link and QR
/// code show at once, then revoked after asking, checking the deployment after each.
fn invites(cx: &mut HeadlessAppContext, window: AnyWindowHandle, admin: &Person, directory: &Path) {
    let listed = || {
        block_on(admin.client.call(operations::list_registration_invites()))
            .expect("reading the registration invites")
            .data
    };
    let before: Vec<String> = listed().into_iter().map(|invite| invite.code).collect();
    open_tab(cx, window, &tr::admin::invites());
    shows(cx, window, &tr::admin::create());
    let note = format!("For {}", admin.name);
    retype(cx, window, &tr::admin::uses(), "invite-create-form", "2");
    press_within(cx, window, &tr::admin::expiry::day(), "invite-create-form");
    support::drive::type_into(cx, window, &tr::admin::note(), &note);
    press_within(cx, window, &tr::admin::create(), "invite-create-form");
    let made = until(cx, window, "the invite made", listed, |now| {
        now.iter().any(|invite| !before.contains(&invite.code))
    })
    .into_iter()
    .find(|invite| !before.contains(&invite.code))
    .expect("the new invite");
    assert_eq!(made.max_uses, 2);
    assert_eq!(made.note.as_deref(), Some(note.as_str()));
    let lasts = made.expires_at.expect("a day to run") - made.created_at;
    assert_eq!(lasts.num_hours(), 24, "it runs for a day");
    // Its link and QR code show at once.
    shows(cx, window, &tr::qr::invite_label(&made.code));
    settle(cx, window, "the invite's link", |window| {
        window.find_all_by_role(Role::Note).iter().any(|note| {
            note.label()
                .is_some_and(|link| link.ends_with(&format!("/register?invite={}", made.code)))
        })
    });
    save(cx, window, directory, "invite-made");
    support::drive::press(cx, window, "escape");
    settle(cx, window, "the invite listed", |window| {
        !window
            .find_all_by_label(&tr::admin::revoke_label(&made.code))
            .is_empty()
    });
    save(cx, window, directory, "invites");

    // It is revoked, after asking.
    press_role(
        cx,
        window,
        &tr::admin::revoke_label(&made.code),
        Role::Button,
    );
    let heading = tr::admin::revoke_heading();
    settle(cx, window, "the confirmation", |window| {
        window
            .find_all_by_label(&heading)
            .iter()
            .any(|element| element.role() == Some(Role::Dialog))
    });
    save(cx, window, directory, "invite-revoke");
    press_role(cx, window, &tr::admin::revoke(), Role::Button);
    settle(cx, window, "the confirmation closed", |window| {
        !window
            .find_all_by_label(&heading)
            .iter()
            .any(|element| element.role() == Some(Role::Dialog))
    });
    until(cx, window, "the invite revoked", listed, |now| {
        now.iter()
            .any(|invite| invite.code == made.code && invite.revoked_at.is_some())
    });
    settle(cx, window, "the invite shown revoked", |window| {
        window
            .find_all_by_label(&tr::admin::revoke_label(&made.code))
            .is_empty()
    });
    save(cx, window, directory, "invite-revoked");
}

/// Deployment roles: one made, named, given a permission and a colour, then deleted after
/// asking, checking the deployment after each.
fn roles(cx: &mut HeadlessAppContext, window: AnyWindowHandle, admin: &Person, directory: &Path) {
    let listed = || {
        block_on(admin.client.call(operations::list_deployment_roles()))
            .expect("reading the deployment roles")
            .data
    };
    // Roles a failed earlier run left are known by the name this step gives them.
    for stale in listed()
        .iter()
        .filter(|role| role.name.starts_with(ROLE_PREFIX))
    {
        block_on(
            admin
                .client
                .call(operations::delete_deployment_role(&stale.id)),
        )
        .expect("deleting a role an earlier run left");
    }
    let before: Vec<_> = listed().into_iter().map(|role| role.id).collect();
    open_tab(cx, window, &tr::admin::deployment_roles());
    press_role(cx, window, &tr::roles::create(), Role::Button);
    let made = until(cx, window, "the role made", listed, |now| {
        now.iter().any(|role| !before.contains(&role.id))
    })
    .into_iter()
    .find(|role| !before.contains(&role.id))
    .expect("the new role");
    // The new role is chosen, and its editor shows it.
    settle(cx, window, "the new role chosen", |window| {
        window
            .find_all_by_role(Role::Row)
            .iter()
            .any(|row| row.label() == Some(made.name.as_str()) && row.selected() == Some(true))
    });
    let name = format!("{ROLE_PREFIX}{}", admin.name);
    retype(cx, window, &tr::roles::name_label(), ID_ROLES, &name);
    let (jobs, _) = deployment_permission_text(DeploymentPermission::ViewJobs);
    press_within(cx, window, &jobs, ID_ROLES);
    press_within(cx, window, &tr::roles::color_label(), ID_ROLES);
    save(cx, window, directory, "role-edit");
    press_within(cx, window, &tr::roles::save(), ID_ROLES);
    until(cx, window, "the role saved", listed, |now| {
        now.iter().any(|role| {
            role.id == made.id
                && role.name == name
                && role.permissions == [DeploymentPermission::ViewJobs]
                && role.hue.is_some()
        })
    });
    settle(cx, window, "the role listed by its new name", |window| {
        window
            .find_all_by_role(Role::Row)
            .iter()
            .any(|row| row.label() == Some(name.as_str()))
    });
    save(cx, window, directory, "role-saved");

    // It is deleted, after asking.
    press_within(cx, window, &tr::roles::delete(), ID_ROLES);
    shows(cx, window, &tr::roles::delete_confirm(&name));
    press_within(cx, window, &tr::roles::delete(), ID_ROLES);
    until(cx, window, "the role deleted", listed, |now| {
        !now.iter().any(|role| role.id == made.id)
    });
    settle(cx, window, "the role gone from the list", |window| {
        !window
            .find_all_by_role(Role::Row)
            .iter()
            .any(|row| row.label() == Some(name.as_str()))
    });
}

/// The deployment roles tab's section, which its controls are found within.
const ID_ROLES: &str = "admin-roles";

/// What the roles this driver makes are named after: this, then the signed-in account's name.
const ROLE_PREFIX: &str = "Role of ";

/// The deployment's settings: its display name set and then cleared, which sends `null`, a
/// document published, and policies changed, checking what the deployment holds after each, and
/// leaving each as it was found.
fn settings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    let profile = || {
        block_on(admin.client.call(operations::get_deployment_profile()))
            .expect("reading the deployment's profile")
    };
    let policies = || {
        block_on(admin.client.call(operations::get_settings()))
            .expect("reading the deployment's policies")
    };
    let privacy = || {
        block_on(admin.client.call(operations::get_document(
            &DocumentKind::PrivacyPolicy,
            &Default::default(),
        )))
        .expect("reading the Privacy Policy")
        .body
    };
    let (first_name, first_policies, first_privacy) =
        (profile().display_name, policies(), privacy());

    open_tab(cx, window, &tr::admin::settings());
    shows(cx, window, &tr::admin::save_settings());
    shows(cx, window, &tr::admin::publish_document());
    save(cx, window, directory, "settings");

    // A display name is saved, then cleared, which the deployment keeps as none.
    let name = format!("Deployment of {}", admin.name);
    retype(
        cx,
        window,
        &tr::admin::display_name(),
        "deployment-name-form",
        &name,
    );
    press_within(
        cx,
        window,
        &tr::admin::save_display_name(),
        "deployment-name-form",
    );
    until(cx, window, "the display name saved", profile, |now| {
        now.display_name.as_deref() == Some(name.as_str())
    });
    shows(cx, window, &tr::admin::display_name_saved());
    save(cx, window, directory, "settings-name");
    retype(
        cx,
        window,
        &tr::admin::display_name(),
        "deployment-name-form",
        "",
    );
    press_within(
        cx,
        window,
        &tr::admin::save_display_name(),
        "deployment-name-form",
    );
    until(cx, window, "the display name cleared", profile, |now| {
        now.display_name.is_none()
    });
    if let Some(first) = &first_name {
        retype(
            cx,
            window,
            &tr::admin::display_name(),
            "deployment-name-form",
            first,
        );
        press_within(
            cx,
            window,
            &tr::admin::save_display_name(),
            "deployment-name-form",
        );
        until(cx, window, "the display name restored", profile, |now| {
            now.display_name.as_ref() == Some(first)
        });
    }

    // The Privacy Policy is published as typed.
    let body = format!("# Privacy\n\nWritten by {}.", admin.name);
    let policy = tr::documents::privacy_policy();
    retype(cx, window, &policy, "document-privacy-form", &body);
    press_within(
        cx,
        window,
        &tr::admin::publish_document(),
        "document-privacy-form",
    );
    until(cx, window, "the Privacy Policy published", privacy, |now| {
        now.as_deref() == Some(body.as_str())
    });
    shows(cx, window, &tr::admin::document_published());
    save(cx, window, directory, "settings-document");
    markdown_a_size_down(cx, window, &policy, "document-privacy-form", "# Privacy");
    match &first_privacy {
        None => {
            press_within(
                cx,
                window,
                &tr::admin::withdraw_document(),
                "document-privacy-form",
            );
            until(
                cx,
                window,
                "the Privacy Policy withdrawn",
                privacy,
                Option::is_none,
            );
            shows(cx, window, &tr::admin::document_withdrawn());
        }
        Some(first) => {
            block_on(admin.client.call(operations::publish_document(
                &DocumentKind::PrivacyPolicy,
                &PublishDocumentRequest {
                    body: first.clone(),
                },
            )))
            .expect("restoring the Privacy Policy");
        }
    }

    // A count and a toggle are changed together; only they are sent.
    let limit = first_policies.custom_emoji_limit + 1;
    retype(
        cx,
        window,
        &tr::admin::custom_emoji_limit(),
        "policies-form",
        &limit.to_string(),
    );
    press_within(
        cx,
        window,
        &tr::admin::file_transfers_allowed(),
        "policies-form",
    );
    press_within(cx, window, &tr::admin::save_settings(), "policies-form");
    let changed = until(cx, window, "the policies saved", policies, |now| {
        now.custom_emoji_limit == limit && now.file_transfers != first_policies.file_transfers
    });
    assert_eq!(
        changed.event_stream_mib, first_policies.event_stream_mib,
        "a policy left alone was sent"
    );
    shows(cx, window, &tr::admin::settings_saved());
    save(cx, window, directory, "settings-policies");
    retype(
        cx,
        window,
        &tr::admin::custom_emoji_limit(),
        "policies-form",
        &first_policies.custom_emoji_limit.to_string(),
    );
    press_within(
        cx,
        window,
        &tr::admin::file_transfers_allowed(),
        "policies-form",
    );
    press_within(cx, window, &tr::admin::save_settings(), "policies-form");
    until(cx, window, "the policies restored", policies, |now| {
        *now == first_policies
    });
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
    let _member = Person::new(&io, &origin);
    operator(&command, &["admin", "grant", &admin.name]);
    let _moderating = TopRole::allowing(&command, &admin.client, &MODERATION);

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &admin.name, WINDOW);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    open_dashboard(&mut cx, window);
    overview(&mut cx, window, &directory);
    fleet(&mut cx, window, &admin, &directory);
    jobs(&mut cx, window, &directory);
    transfers(&mut cx, window, &admin, &directory);
    invites(&mut cx, window, &admin, &directory);
    roles(&mut cx, window, &admin, &directory);
    settings(&mut cx, window, &admin, &directory);
}
