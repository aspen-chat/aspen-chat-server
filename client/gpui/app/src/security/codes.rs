//! The recovery codes a first second factor, or getting new ones, issued (`RecoveryCodesDialog`):
//! shown once, to copy or save, and closed only by saying they are saved. Closing it records
//! that the account has a second factor, which lifts a deployment's requirement to add one and
//! with it the enrollment screen.

use crate::dialogs::{self, Enter};
use crate::files::save_made;
use crate::fonts::CodeFont;
use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Client;
use aspen_client_io::Io;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

/// Shows `codes` over what is open.
pub fn show(client: &Client, io: &Io, codes: Vec<String>, window: &mut Window, cx: &mut App) {
    let shown = cx.new(|_| RecoveryCodes {
        client: client.clone(),
        io: io.clone(),
        codes,
        copied: false,
    });
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .w(px(440.))
            .title(tr::security::codes_heading())
            .close_button(false)
            .overlay_closable(false)
            .keyboard(false)
            .child(shown.clone())
    });
}

struct RecoveryCodes {
    client: Client,
    io: Io,
    codes: Vec<String>,
    copied: bool,
}

impl RecoveryCodes {
    fn text(&self) -> String {
        self.codes.join("\n")
    }
}

impl Drop for RecoveryCodes {
    fn drop(&mut self) {
        self.client.mark_enrolled();
    }
}

impl Render for RecoveryCodes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let rows: Vec<_> = self
            .codes
            .chunks(2)
            .enumerate()
            .map(|(row, pair)| {
                h_flex()
                    .gap_6()
                    .children(pair.iter().enumerate().map(|(at, code)| {
                        crate::spoken::said(("recovery-code", row * 2 + at), code.clone())
                            .role(Role::ListItem)
                            .w(px(160.))
                            .test_support()
                    }))
            })
            .collect();
        v_flex()
            .id("recovery-codes")
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(tr::security::codes_prompt()),
            )
            .child(
                v_flex()
                    .id("recovery-codes-list")
                    .role(Role::List)
                    .aria_label(tr::security::recovery_heading())
                    .gap_1()
                    .rounded_md()
                    .px_4()
                    .py_3()
                    .bg(tokens.surface)
                    .code_font(cx)
                    .text_sm()
                    .children(rows)
                    .test_support(),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("recovery-codes-copy")
                                    .outline()
                                    .icon(Icon::Copy.sized(14.))
                                    .label(if self.copied {
                                        tr::security::copied()
                                    } else {
                                        tr::security::copy()
                                    })
                                    .on_click(cx.listener(|codes, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            codes.text(),
                                        ));
                                        codes.copied = true;
                                        crate::announce::announce(tr::security::copied(), cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("recovery-codes-download")
                                    .outline()
                                    .icon(Icon::DownloadSimple.sized(14.))
                                    .label(tr::security::download())
                                    .on_click(cx.listener(|codes, _, window, cx| {
                                        let bytes = (codes.text() + "\n").into_bytes();
                                        save_made(
                                            &codes.io,
                                            tr::security::download_name(),
                                            bytes,
                                            "text/plain",
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .child(
                        Button::new("recovery-codes-saved")
                            .primary()
                            .large()
                            .label(tr::security::saved_them())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
