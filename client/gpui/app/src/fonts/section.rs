//! Settings' Fonts section (`FontsSection.tsx`): the fonts text and code are drawn in on this
//! install, each chosen from Aspen's own and the families of the reader's font library
//! (`library`), and the library's families, which files are added to and families removed from.
//! Each family is listed in itself, with Aspen's faces drawing what it lacks.

use super::library::{self, Chosen, LibraryError, Refusal, Refused};
use super::{FontRole, font_for};
use crate::icons::Icon;
use crate::manage::drawn_hint;
use crate::named_menu::NamedDropdownMenu as _;
use crate::settings::column;
use crate::spoken::said;
use crate::theme::ActiveTokens as _;
use aspen_client_core::font_file::FontFileProblem;
use aspen_client_core::font_library::FontFamily;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::net::Storage;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

pub struct FontsSection {
    /// The install's storage, which remembers the family chosen for each role.
    storage: Rc<dyn Storage>,
    /// The files the last addition refused, each with its reason.
    refused: Vec<Refused>,
    /// Why the library could not be read or changed, until the next choice or change.
    error: Option<LibraryError>,
    _library: Subscription,
}

impl FontsSection {
    /// The section, which registers every family of the library so each is listed in itself.
    pub fn new(storage: Rc<dyn Storage>, cx: &mut Context<Self>) -> Self {
        let error = match library::families(cx) {
            Ok(families) => {
                library::load(names(&families), cx).detach();
                None
            }
            Err(error) => Some(error),
        };
        FontsSection {
            storage,
            refused: Vec::new(),
            error,
            _library: cx.observe_global::<library::Library>(|_, cx| {
                // A family added, or registered again after its faces changed, is shown in
                // itself once read.
                if let Ok(families) = library::families(cx) {
                    library::load(names(&families), cx).detach();
                }
                cx.notify();
            }),
        }
    }

    /// The family chosen for `role`, as remembered; `None` for Aspen's own.
    fn chosen(&self, role: FontRole) -> Option<String> {
        self.storage.get(role.storage_key())
    }

    fn choose(&mut self, role: FontRole, family: Option<String>, cx: &mut Context<Self>) {
        self.error = None;
        let choosing = library::choose(role, family, self.storage.clone(), cx);
        cx.spawn(async move |section, cx| {
            let chosen = choosing.await;
            let _ = section.update(cx, |section, cx| {
                match chosen {
                    Ok(Chosen::Applied(_) | Chosen::Superseded) => {}
                    Err(error) => section.failed(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        let picking = pick_files(cx);
        cx.spawn(async move |section, cx| {
            let picked = picking.await;
            if picked.is_empty() {
                return;
            }
            let Ok(adding) = section.update(cx, |section, cx| {
                section.error = None;
                library::add(picked, section.storage.clone(), cx)
            }) else {
                return;
            };
            let added = adding.await;
            let _ = section.update(cx, |section, cx| {
                match added {
                    Ok(refused) => {
                        for refused in &refused {
                            crate::announce::announce(refusal_text(refused), cx);
                        }
                        section.refused = refused;
                    }
                    Err(error) => {
                        section.refused.clear();
                        section.failed(error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove(&mut self, family: String, cx: &mut Context<Self>) {
        self.error = None;
        let removing = library::remove(family.clone(), self.storage.clone(), cx);
        cx.spawn(async move |section, cx| {
            let removed = removing.await;
            let _ = section.update(cx, |section, cx| {
                match removed {
                    Ok(()) => {
                        for role in FontRole::ALL {
                            if section.chosen(role).as_deref() == Some(family.as_str()) {
                                section.choose(role, None, cx);
                            }
                        }
                    }
                    Err(error) => section.failed(error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn failed(&mut self, error: LibraryError, cx: &mut App) {
        self.error = Some(error);
        crate::announce::announce(error_text(error), cx);
    }

    /// The choice of `role`'s font: Aspen's own or a family of the library, each named in itself.
    fn select(&self, role: FontRole, families: &[FontFamily], cx: &mut Context<Self>) -> Div {
        let chosen = self.chosen(role);
        let label = match role {
            FontRole::Text => tr::fonts::text(),
            FontRole::Code => tr::fonts::code(),
        };
        let own = match role {
            FontRole::Text => tr::fonts::text_default(),
            FontRole::Code => tr::fonts::code_default(),
        };
        let options: Vec<(Option<String>, String, Font)> =
            std::iter::once((None, own.clone(), shown_in(role, None)))
                .chain(families.iter().map(|family| {
                    let alias = library::alias_of(&family.name, cx);
                    (
                        Some(family.name.clone()),
                        family.name.clone(),
                        shown_in(role, alias.as_deref()),
                    )
                }))
                .collect();
        let (shown, shown_font) = options
            .iter()
            .find(|(family, ..)| *family == chosen)
            .map(|(_, name, font)| (name.clone(), font.clone()))
            .unwrap_or_else(|| (own, shown_in(role, None)));
        let view = cx.entity().downgrade();
        let id = match role {
            FontRole::Text => "settings-font-text",
            FontRole::Code => "settings-font-code",
        };
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.clone()),
            )
            .child(
                h_flex().flex_row_dir(cx).child(
                    Button::new(id)
                        .outline()
                        .child(div().font(shown_font).child(shown.clone()))
                        .icon(KitIcon::new(Icon::CaretDown).xsmall())
                        .accessibility_label(format!("{label}, {shown}"))
                        .named_menu(label, move |menu, _, _| {
                            options.iter().fold(menu, |menu, (family, name, font)| {
                                let (view, family) = (view.clone(), family.clone());
                                let (drawn, font) = (name.clone(), font.clone());
                                menu.item(
                                    PopupMenuItem::element(move |_, _| {
                                        div().font(font.clone()).child(drawn.clone())
                                    })
                                    .accessibility_label(name.clone())
                                    .checked(family == chosen)
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = view.update(
                                                cx,
                                                |section: &mut FontsSection, cx| {
                                                    section.choose(role, family.clone(), cx)
                                                },
                                            );
                                        },
                                    ),
                                )
                            })
                        }),
                ),
            )
    }

    /// The library's families, each in itself with how many files it holds and a way to remove
    /// it.
    fn yours(&self, families: &[FontFamily], cx: &mut Context<Self>) -> Div {
        let tokens = cx.tokens();
        let heading = tr::fonts::your_fonts();
        v_flex()
            .gap_1()
            .child(
                crate::spoken::heading("settings-your-fonts", 4, heading)
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM),
            )
            .map(|list| {
                if families.is_empty() {
                    return list.child(
                        said("settings-no-fonts", tr::fonts::no_fonts())
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .test_support(),
                    );
                }
                list.children(families.iter().enumerate().map(|(at, family)| {
                    let alias = library::alias_of(&family.name, cx);
                    let view = cx.entity().downgrade();
                    let name = family.name.clone();
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    said(("settings-font-family", at), family.name.clone())
                                        .text_sm()
                                        .truncate()
                                        .font(shown_in(FontRole::Text, alias.as_deref()))
                                        .test_support(),
                                )
                                .child(
                                    said(
                                        ("settings-font-files", at),
                                        tr::fonts::files(family.faces.len()),
                                    )
                                    .text_xs()
                                    .text_color(tokens.ink_muted)
                                    .test_support(),
                                ),
                        )
                        .child(
                            Button::new(("settings-font-remove", at))
                                .outline()
                                .small()
                                .label(tr::fonts::remove())
                                .accessibility_label(tr::fonts::remove_family(&family.name))
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |section: &mut FontsSection, cx| {
                                        section.remove(name.clone(), cx)
                                    });
                                }),
                        )
                }))
            })
    }
}

impl Render for FontsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let families = library::families(cx).unwrap_or_default();
        let tokens = cx.tokens();
        let selects: Vec<Div> = FontRole::ALL
            .into_iter()
            .map(|role| self.select(role, &families, cx))
            .collect();
        let yours = self.yours(&families, cx);
        let view = cx.entity().downgrade();
        let problems: Vec<String> = self
            .error
            .map(error_text)
            .into_iter()
            .chain(self.refused.iter().map(refusal_text))
            .collect();
        column("settings-fonts")
            .children(selects)
            .child(yours)
            .child(
                h_flex().flex_row_dir(cx).child(
                    Button::new("settings-font-add")
                        .outline()
                        .icon(Icon::Plus)
                        .label(tr::fonts::add())
                        .accessibility_description(tr::settings::hints::fonts())
                        .on_click(move |_, _, cx| {
                            let _ =
                                view.update(cx, |section: &mut FontsSection, cx| section.pick(cx));
                        }),
                ),
            )
            .child(drawn_hint(
                "settings-font-add",
                tr::settings::hints::fonts(),
                cx,
            ))
            .when(!problems.is_empty(), |section| {
                section.child(
                    v_flex()
                        .id("settings-fonts-problems")
                        .role(Role::Alert)
                        .gap_1()
                        .text_xs()
                        .text_color(tokens.danger)
                        .children(problems.into_iter().enumerate().map(|(at, problem)| {
                            said(("settings-font-problem", at), problem).test_support()
                        })),
                )
            })
    }
}

/// The font files the reader picks, through the system's picker or the browser's; none where they
/// pick none.
fn pick_files(cx: &mut Context<FontsSection>) -> Task<Vec<library::Source>> {
    #[cfg(not(target_family = "wasm"))]
    {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr::fonts::add().into()),
        });
        cx.spawn(async move |_, _| match picked.await {
            Ok(Ok(paths)) => paths.unwrap_or_default(),
            Err(_) => Vec::new(),
            Ok(Err(error)) => {
                log::warn!("the file picker could not be opened: {error:#}");
                Vec::new()
            }
        })
    }
    #[cfg(target_family = "wasm")]
    {
        let picking = aspen_client_io::Io.pick_files();
        cx.spawn(async move |_, _| {
            picking.await.unwrap_or_else(|error| {
                log::warn!("the files picked could not be read: {error}");
                Vec::new()
            })
        })
    }
}

/// `role`'s font shown in the family registered as `alias`, or in Aspen's own where `None`.
fn shown_in(role: FontRole, alias: Option<&str>) -> Font {
    font_for(role, alias, &i18n::shown().locale)
}

fn names(families: &[FontFamily]) -> Vec<String> {
    families.iter().map(|family| family.name.clone()).collect()
}

fn refusal_text(refused: &Refused) -> String {
    let file = &refused.file_name;
    match refused.refusal {
        Refusal::Font(FontFileProblem::Woff2) => tr::fonts::woff2(file),
        Refusal::Font(FontFileProblem::Collection) => tr::fonts::collection(file),
        Refusal::Font(FontFileProblem::Unrecognized) => tr::fonts::unrecognized(file),
        Refusal::Font(FontFileProblem::Unnamed) => tr::fonts::unnamed(file),
        Refusal::Unreadable => tr::fonts::unreadable(file),
    }
}

fn error_text(error: LibraryError) -> String {
    let in_browser = cfg!(target_family = "wasm");
    match (error, in_browser) {
        (LibraryError::Read, true) => tr::fonts::read_failed(),
        (LibraryError::Read, false) => tr::fonts::read_failed_app(),
        (LibraryError::Save, true) => tr::fonts::save_failed(),
        (LibraryError::Save, false) => tr::fonts::save_failed_app(),
    }
}
