//! About Aspen (`AboutDialog`, `client/docs/architecture/about.md`): the deployment the caller is
//! on, the versions of this app, the server, and the protocol each speaks, the deployment's
//! policies, and the caller's rights under the licence; and what the build it reads its versions
//! and attributions from says of itself ([`Shipped`]).

use crate::dialogs::{self, Enter, LargeDialog as _, PlanesDialog as _, PlanesFrame, plane};
use crate::failure::failure_text;
use crate::pages::{self, Page};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::DocumentKind;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::federation::Protocol;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::path::{Path, PathBuf};

/// The Mozilla Public License 2.0, which Aspen is under.
const LICENSE_URL: &str = "https://www.mozilla.org/en-US/MPL/2.0/";

/// The client's version, from `client/package.json` (`build.rs`).
pub const VERSION: &str = env!("ASPEN_CLIENT_VERSION");

/// What a binary says of itself: the commit it was built from and what it ships, written by its
/// build script (`aspen_attributions`) and handed to the app as it starts ([`install`]).
pub struct Shipped {
    /// Twelve characters of the commit; `None` when the build was given none.
    pub commit: Option<&'static str>,
    /// Whether the checkout had changes of its own.
    pub modified: bool,
    /// Where the source of this build is: the project's repository, at the commit when the build
    /// had no changes of its own.
    pub source: &'static str,
    /// The project's issue tracker, where a mistake in the app or a translation is reported.
    pub issues: &'static str,
    /// GPUI's version, the runtime the app draws with.
    pub gpui: &'static str,
    /// Every package the build ships, packed ([`aspen_attributions::Attributions::pack`]).
    pub attributions: Listing,
    /// Where Chromium's notices ship, from the directory of the app's executable
    /// ([`aspen_attributions::chromium_notices_from_executable`]); `None` for a build that ships
    /// no Chromium. An absolute path is taken as it is.
    pub chromium_notices: Option<&'static str>,
}

/// The list of what a build ships, in the binary.
#[cfg(not(target_family = "wasm"))]
pub type Listing = &'static [u8];
/// The path the list of what a build ships is served at beside the app, which fetches it when the
/// attributions page opens: in the module, every page load would carry its texts.
#[cfg(target_family = "wasm")]
pub type Listing = &'static str;

struct Installed(&'static Shipped);

impl Global for Installed {}

/// Gives About and the attributions page what this build says of itself; called as the app
/// opens. A build that never calls it shows the app's version alone and lists no packages.
pub fn install(shipped: &'static Shipped, cx: &mut App) {
    cx.set_global(Installed(shipped));
}

/// What the build said of itself, if it said anything.
pub fn shipped(cx: &App) -> Option<&'static Shipped> {
    cx.try_global::<Installed>().map(|installed| installed.0)
}

/// Where this copy of the app keeps Chromium's notices, if its build ships Chromium: the path
/// [`Shipped::chromium_notices`] names, from the directory of the running executable, or where no
/// package was laid out around it, the file Cargo left there with the rest of CEF's. What
/// [`Shipped::chromium_notices`] names is answered even where neither is there.
pub fn chromium_notices(shipped: &Shipped) -> Option<PathBuf> {
    let from_executable = shipped.chromium_notices?;
    let executable = std::env::current_exe()
        .inspect_err(|error| log::error!("the app's executable cannot be found: {error}"))
        .ok()?;
    Some(notices_from(executable.parent()?, from_executable))
}

fn notices_from(directory: &Path, shipped: &str) -> PathBuf {
    let shipped = directory.join(shipped);
    let built = directory.join(aspen_attributions::CEF_NOTICES);
    if !shipped.is_file() && built.is_file() {
        built
    } else {
        shipped
    }
}

/// The app's version as the Aspen app row shows it: with the commit and whether it had changes,
/// when the build knows them.
fn app_version(shipped: Option<&Shipped>) -> String {
    match shipped.and_then(|shipped| Some((shipped.commit?, shipped.modified))) {
        None => VERSION.to_owned(),
        Some((commit, false)) => tr::about::app_version(VERSION, commit),
        Some((commit, true)) => tr::about::app_version_modified(VERSION, commit),
    }
}

/// A protocol as About names it: one version, or the range a side still speaks.
fn protocol_range(protocol: &Protocol) -> String {
    if protocol.minimum == protocol.version {
        protocol.version.to_string()
    } else {
        tr::about::protocol_range(protocol.minimum, protocol.version)
    }
}

/// Opens About Aspen over Settings.
pub fn open(sync: &Sync, window: &mut Window, cx: &mut App) {
    let about = cx.new(|cx| About::new(sync.clone(), window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog, window, cx| {
        dialog
            .w(PlanesFrame::Narrow.width(window))
            .large()
            .holds_planes(cx)
            .title(tr::about::heading())
            .child(about.clone())
    });
}

/// What a row of the versions says.
enum Value {
    Known(String),
    /// The server's to answer, and on its way: a skeleton `width` wide stands in.
    Coming {
        id: &'static str,
        width: f32,
    },
}

struct About {
    sync: Sync,
    deployment: Option<String>,
    /// What the server says it runs and speaks; `Some(Err)` when it could not be asked.
    server: Option<Result<(String, Protocol), String>>,
    _reads: Task<()>,
}

impl About {
    fn new(sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let client = sync.client().clone();
        let reads = cx.spawn_in(window, async move |about, cx| {
            let profile = client.deployment_profile().await.ok();
            let methods = client
                .call(aspen_client_api::operations::auth_methods(
                    &aspen_client_api::operations::AuthMethodsHeaders::default(),
                ))
                .await;
            let _ = about.update(cx, |about, cx| {
                let origin = about.sync.client().base_url().to_owned();
                about.deployment = Some(
                    profile
                        .and_then(|profile| profile.display_name)
                        .unwrap_or(origin.clone()),
                );
                about.server = Some(
                    methods
                        .map(|methods| {
                            (
                                format!("{} {}", methods.software.name, methods.software.version),
                                methods.protocol,
                            )
                        })
                        .map_err(|error| failure_text(&error, &origin)),
                );
                cx.notify();
            });
        });
        About {
            sync,
            deployment: None,
            server: None,
            _reads: reads,
        }
    }
}

/// A heading of one of About's planes.
fn plane_heading(id: &'static str, text: String, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(2)
        .aria_label(text.clone())
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.tokens().ink_muted)
        .child(text)
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let row = |label: String, value: Value| {
            h_flex()
                .gap_3()
                .justify_between()
                .text_sm()
                .child(div().flex_none().text_color(tokens.ink_muted).child(label))
                .child(match value {
                    Value::Known(value) => {
                        div().min_w_0().text_right().child(value).into_any_element()
                    }
                    Value::Coming { id, width } => waiting::loading(id)
                        .child(waiting::skeleton().h(px(14.)).w(px(width)))
                        .into_any_element(),
                })
        };
        let ours = aspen_client_core::protocol::client_protocol();
        let (server, protocol) = match &self.server {
            None => (
                Value::Coming {
                    id: "about-server-loading",
                    width: 96.,
                },
                Value::Coming {
                    id: "about-protocol-loading",
                    width: 160.,
                },
            ),
            Some(Err(_)) => (
                Value::Known(tr::about::server_unknown()),
                Value::Known(tr::about::server_unknown()),
            ),
            Some(Ok((software, theirs))) => (
                Value::Known(software.clone()),
                Value::Known(tr::about::protocol_versions(
                    protocol_range(&ours),
                    protocol_range(theirs),
                )),
            ),
        };
        let shipped = shipped(cx);
        let policy = |id: &'static str, label: String, kind: DocumentKind| {
            let client = self.sync.client().clone();
            Button::new(id)
                .link()
                .label(label)
                .on_click(move |_, window, cx| {
                    pages::open(
                        Page::Document {
                            kind,
                            client: client.clone(),
                        },
                        window,
                        cx,
                    )
                })
        };
        v_flex()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(crate::welcome::aspen_icon(px(48.), cx))
                    .children(
                        self.deployment
                            .clone()
                            .map(|deployment| div().child(tr::about::on_deployment(deployment))),
                    ),
            )
            .child(
                plane(cx)
                    .gap_1()
                    .child(plane_heading("about-versions", tr::about::versions(), cx))
                    .child(row(tr::about::app(), Value::Known(app_version(shipped))))
                    // A browser's page names no desktop app, as the TypeScript client's names none.
                    .children(
                        shipped
                            .filter(|_| !cfg!(target_family = "wasm"))
                            .map(|shipped| {
                                row(
                                    tr::about::desktop(),
                                    Value::Known(tr::about::desktop_version_gpui(shipped.gpui)),
                                )
                            }),
                    )
                    .child(row(tr::about::server(), server))
                    .child(row(tr::about::protocol(), protocol))
                    .child(
                        h_flex().child(
                            Button::new("about-attributions")
                                .link()
                                .label(tr::about::attributions())
                                .on_click(|_, window, cx| {
                                    pages::open(Page::Attributions, window, cx)
                                }),
                        ),
                    ),
            )
            .child(
                plane(cx)
                    .gap_1()
                    .child(plane_heading(
                        "about-policies",
                        self.deployment
                            .clone()
                            .map_or_else(tr::documents::heading, tr::documents::heading_named),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .id("about-policy-links")
                            .role(Role::Navigation)
                            .aria_label(tr::documents::links_label())
                            .flex_wrap()
                            .gap_x_4()
                            .child(policy(
                                "about-privacy-policy",
                                tr::documents::privacy_policy(),
                                DocumentKind::PrivacyPolicy,
                            ))
                            .child(policy(
                                "about-terms-of-use",
                                tr::documents::terms_of_use(),
                                DocumentKind::TermsOfUse,
                            )),
                    ),
            )
            .child(
                plane(cx)
                    .gap_1()
                    .child(plane_heading("about-rights", tr::about::your_rights(), cx))
                    .child(div().text_sm().child(tr::about::your_rights_summary()))
                    .child(
                        h_flex()
                            .gap_4()
                            .child(
                                Button::new("about-license")
                                    .link()
                                    .label(tr::about::read_license())
                                    .on_click(|_, _, cx| cx.open_url(LICENSE_URL)),
                            )
                            .children(shipped.map(|shipped| {
                                Button::new("about-source")
                                    .link()
                                    .label(tr::about::source_code())
                                    .on_click(move |_, _, cx| cx.open_url(shipped.source))
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped(commit: Option<&'static str>, modified: bool) -> Shipped {
        Shipped {
            commit,
            modified,
            source: "https://example.com/aspen",
            issues: "https://example.com/aspen/issues",
            gpui: "0.3.0",
            attributions: &[],
            chromium_notices: None,
        }
    }

    #[::core::prelude::v1::test]
    fn the_notices_are_the_shipped_file_or_the_one_cargo_left() {
        let directory =
            std::env::temp_dir().join(format!("aspen-chromium-notices-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the temporary directory is writable");
        let shipped = directory.join(aspen_attributions::CHROMIUM_NOTICES);
        let built = directory.join(aspen_attributions::CEF_NOTICES);
        let found = || notices_from(&directory, aspen_attributions::CHROMIUM_NOTICES);
        assert_eq!(
            found(),
            shipped,
            "a copy with neither says where they belong"
        );
        std::fs::write(&built, "cargo's").expect("the directory is writable");
        assert_eq!(found(), built);
        std::fs::write(&shipped, "a package's").expect("the directory is writable");
        assert_eq!(found(), shipped);
        std::fs::remove_dir_all(&directory).expect("the directory was just made");
    }

    #[::core::prelude::v1::test]
    fn the_version_names_the_commit_and_its_changes() {
        aspen_client_core::i18n::show(aspen_client_core::i18n::resolve("en", &[]));
        assert_eq!(app_version(None), VERSION);
        assert_eq!(app_version(Some(&shipped(None, false))), VERSION);
        assert_eq!(
            app_version(Some(&shipped(Some("0123456789ab"), false))),
            format!("{VERSION}, built from 0123456789ab")
        );
        assert_eq!(
            app_version(Some(&shipped(Some("0123456789ab"), true))),
            format!("{VERSION}, built from 0123456789ab with changes")
        );
    }
}
