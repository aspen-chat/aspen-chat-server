//! The Open Source Attributions page (`AttributionsScreen`, `client/docs/architecture/about.md`):
//! every package this build ships, grouped by part, each with its version, licence, and website,
//! and its licence texts in a dialog of their own when asked for. A filter narrows every part by
//! name or licence. The list is what the binary's build script wrote ([`crate::about::Shipped`]),
//! unpacked when the page opens, since its texts together are megabytes.

use crate::about;
use crate::dialogs::{self, Enter};
use crate::fonts::CODE_FAMILY;
use crate::manage::hint;
use crate::theme::ActiveTokens as _;
use aspen_attributions::{Attributions, Package, PartKind};
use aspen_client_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// Each row's height: a package's name and version over its licence, or a part's heading.
const ROW_HEIGHT: Pixels = px(52.);

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A part's heading, with how many of its packages the filter finds.
    Part {
        part: usize,
        count: usize,
    },
    Package {
        part: usize,
        package: usize,
    },
}

pub struct AttributionsPage {
    /// The list, or why it could not be read; `None` for a build that lists nothing.
    list: Option<Result<Rc<Attributions>, String>>,
    query: Entity<InputState>,
    scroll: UniformListScrollHandle,
    _query: Subscription,
}

impl AttributionsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr::about::find()));
        let watch = cx.subscribe_in(&query, window, |_, _, _: &InputEvent, _, cx| cx.notify());
        let list = about::shipped(cx).map(|shipped| {
            Attributions::unpack(shipped.attributions)
                .map(Rc::new)
                .inspect_err(|error| log::error!("{error}"))
        });
        AttributionsPage {
            list,
            query,
            scroll: UniformListScrollHandle::new(),
            _query: watch,
        }
    }

    /// The page's title, as the window is titled while it shows.
    pub fn title() -> String {
        tr::about::attributions()
    }
}

/// Whether `query`, lowercased, finds `package` by its name or its licence.
fn finds(package: &Package, query: &str) -> bool {
    query.is_empty()
        || package.name.to_lowercase().contains(query)
        || package.license.to_lowercase().contains(query)
}

/// The rows the filter leaves: each part with a package found, its heading first.
fn rows(list: &Attributions, query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for (part, held) in list.parts.iter().enumerate() {
        let found = held
            .packages
            .iter()
            .enumerate()
            .filter(|(_, package)| finds(package, &query))
            .map(|(package, _)| Row::Package { part, package })
            .collect::<Vec<_>>();
        if found.is_empty() {
            continue;
        }
        rows.push(Row::Part {
            part,
            count: found.len(),
        });
        rows.extend(found);
    }
    rows
}

fn part_name(kind: PartKind) -> String {
    match kind {
        PartKind::App => tr::about::component::app(),
        PartKind::Desktop => tr::about::component::desktop(),
    }
}

/// Opens the licence texts of `package` in a dialog of their own.
/// What the page says in place of its list.
fn said(text: String, cx: &App) -> impl IntoElement + use<> {
    hint(text.clone(), cx)
        .id("attributions-said")
        .aria_label(text)
        .test_support()
}

fn open_texts(
    list: Rc<Attributions>,
    part: usize,
    package: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let held = &list.parts[part].packages[package];
    let title = match &held.version {
        Some(version) => format!("{} {version}", held.name),
        None => held.name.clone(),
    };
    dialogs::open(window, cx, Enter::Nothing, move |dialog, window, cx| {
        let held = &list.parts[part].packages[package];
        let tokens = cx.tokens();
        let room = (window.viewport_size().height - px(200.)).max(px(200.));
        dialog.w(px(640.)).title(title.clone()).child(
            v_flex()
                .id("license-texts")
                .role(Role::ScrollView)
                .max_h(room)
                .overflow_y_scroll()
                .gap_4()
                .when(held.standard_text, |column| {
                    column.child(hint(tr::about::standard_text(), cx))
                })
                .children(held.texts.iter().enumerate().map(|(at, file)| {
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .id(("license-file", at))
                                .role(Role::Heading)
                                .aria_level(3)
                                .aria_label(file.file.clone())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(file.file.clone()),
                        )
                        .child(
                            div()
                                .font_family(CODE_FAMILY)
                                .text_xs()
                                .text_color(tokens.ink)
                                .child(list.texts[file.text].clone()),
                        )
                })),
        )
    });
}

impl AttributionsPage {
    fn row(
        &self,
        list: &Rc<Attributions>,
        at: usize,
        row: Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        match row {
            Row::Part { part, count } => {
                let name = part_name(list.parts[part].kind);
                h_flex()
                    .id(("attribution-part", at))
                    .w_full()
                    .h(ROW_HEIGHT)
                    .items_end()
                    .pb_2()
                    .gap_2()
                    .child(
                        div()
                            .id(("attribution-part-heading", at))
                            .role(Role::Heading)
                            .aria_level(2)
                            .aria_label(name.clone())
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .child(tr::about::package_count(count)),
                    )
                    .into_any_element()
            }
            Row::Package { part, package } => {
                let held = &list.parts[part].packages[package];
                let named = match &held.version {
                    Some(version) => format!("{} {version}", held.name),
                    None => held.name.clone(),
                };
                let license = if held.license.is_empty() {
                    tr::about::license_undeclared()
                } else {
                    held.license.clone()
                };
                let url = held.url.clone();
                let texts = list.clone();
                h_flex()
                    .id(("attribution", at))
                    .role(Role::ListItem)
                    .aria_label(named.clone())
                    .w_full()
                    .h(ROW_HEIGHT)
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(tokens.line)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(named))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(tokens.ink_muted)
                                    .child(div().flex_none().child(tr::about::license()))
                                    .child(div().min_w_0().truncate().child(license)),
                            ),
                    )
                    .children(url.map(|url| {
                        Button::new(("attribution-website", at))
                            .link()
                            .small()
                            .label(tr::about::website())
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    }))
                    .child(
                        Button::new(("attribution-texts", at))
                            .outline()
                            .small()
                            .label(tr::about::show_license())
                            .on_click(move |_, window, cx| {
                                open_texts(texts.clone(), part, package, window, cx)
                            }),
                    )
                    .test_support()
                    .into_any_element()
            }
        }
    }
}

impl Render for AttributionsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let heading = div()
            .id("attributions-heading")
            .role(Role::Heading)
            .aria_level(1)
            .aria_label(Self::title())
            .text_xl()
            .font_weight(FontWeight::SEMIBOLD)
            .child(Self::title())
            .test_support();
        let column = v_flex()
            .size_full()
            .max_w(rems(48.))
            .mx_auto()
            .p_6()
            .gap_3()
            .child(heading)
            .child(div().text_sm().child(tr::about::attributions_intro()));
        let list = match &self.list {
            Some(Ok(list)) => list.clone(),
            Some(Err(_)) => return column.child(said(tr::about::attributions_load_failed(), cx)),
            None => return column.child(said(tr::about::attributions_incomplete(), cx)),
        };
        let query = self.query.read(cx).value().to_string();
        let shown = Rc::new(rows(&list, &query));
        let rows_shown = shown.clone();
        let body = if shown.is_empty() {
            said(tr::about::no_matches(), cx).into_any_element()
        } else {
            uniform_list(
                "attributions-list",
                shown.len(),
                cx.processor(move |page, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|at| {
                            rows_shown.get(at).map(|row| page.row(&list, at, *row, cx))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll)
            .size_full()
            .into_any_element()
        };
        column
            .child(Input::new(&self.query).aria_label(tr::about::find()))
            .child(v_flex().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aspen_attributions::Part;

    fn package(name: &str, license: &str) -> Package {
        Package {
            name: name.to_owned(),
            version: Some("1.0.0".to_owned()),
            license: license.to_owned(),
            url: None,
            texts: Vec::new(),
            standard_text: false,
        }
    }

    fn list() -> Attributions {
        Attributions {
            parts: vec![
                Part {
                    kind: PartKind::App,
                    packages: vec![
                        package("serde", "MIT OR Apache-2.0"),
                        package("ring", "ISC"),
                    ],
                },
                Part {
                    kind: PartKind::Desktop,
                    packages: vec![package("cef", "BSD-3-Clause")],
                },
            ],
            texts: Vec::new(),
        }
    }

    #[::core::prelude::v1::test]
    fn an_empty_filter_lists_every_part_and_package() {
        assert_eq!(
            rows(&list(), "  "),
            [
                Row::Part { part: 0, count: 2 },
                Row::Package {
                    part: 0,
                    package: 0
                },
                Row::Package {
                    part: 0,
                    package: 1
                },
                Row::Part { part: 1, count: 1 },
                Row::Package {
                    part: 1,
                    package: 0
                },
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn the_filter_finds_by_name_or_licence_and_drops_empty_parts() {
        assert_eq!(
            rows(&list(), "isc"),
            [
                Row::Part { part: 0, count: 1 },
                Row::Package {
                    part: 0,
                    package: 1
                }
            ]
        );
        assert_eq!(
            rows(&list(), "CEF"),
            [
                Row::Part { part: 1, count: 1 },
                Row::Package {
                    part: 1,
                    package: 0
                }
            ]
        );
        assert!(rows(&list(), "nothing").is_empty());
    }
}
