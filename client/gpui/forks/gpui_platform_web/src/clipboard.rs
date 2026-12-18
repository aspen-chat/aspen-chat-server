//! Aspen fork: putting text on the clipboard wherever the page runs. The Clipboard API exists only
//! on a secure page (HTTPS, or localhost) and may refuse a write; there the text is copied the
//! older way, selected in a field of its own and copied with the copy command, which iOS Safari
//! honours too.

use wasm_bindgen::prelude::*;

/// Puts `text` on the clipboard. Called within the press that asked for it, as browsers require.
pub(crate) fn write_text(window: &web_sys::Window, text: String) {
    let navigator = window.navigator();
    // `navigator.clipboard` is undefined on a page that is not secure, and calling a method of
    // `undefined` would abort.
    let available = js_sys::Reflect::get(navigator.as_ref(), &"clipboard".into())
        .is_ok_and(|clipboard| !clipboard.is_undefined() && !clipboard.is_null());
    let writing = available.then(|| navigator.clipboard().write_text(&text));
    let window = window.clone();
    let Some(writing) = writing else {
        return copy_selected(&window, &text);
    };
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(error) = wasm_bindgen_futures::JsFuture::from(writing).await {
            log::info!("the Clipboard API refused a write: {error:?}");
            copy_selected(&window, &text);
        }
    });
}

fn copy_selected(window: &web_sys::Window, text: &str) {
    match copy_by_selection(window, text) {
        Ok(true) => {}
        Ok(false) => log::warn!("the browser did not copy"),
        Err(error) => log::warn!("the browser did not copy: {error:?}"),
    }
}

/// Whether the copy command copied `text`. Focus goes back to what held it, the field the keyboard
/// types into.
fn copy_by_selection(window: &web_sys::Window, text: &str) -> Result<bool, JsValue> {
    let document: web_sys::HtmlDocument = window
        .document()
        .ok_or("the window has no document")?
        .unchecked_into();
    let body = document.body().ok_or("the document has no body")?;
    let field: web_sys::HtmlTextAreaElement =
        document.create_element("textarea")?.unchecked_into();
    field.set_value(text);
    // Read-only keeps the on-screen keyboard from opening; 16px keeps iOS from zooming in on it.
    field.set_read_only(true);
    field.set_attribute("aria-hidden", "true")?;
    let style = field.style();
    for (property, value) in [
        ("position", "fixed"),
        ("top", "0"),
        ("left", "0"),
        ("width", "1px"),
        ("height", "1px"),
        ("opacity", "0"),
        ("font-size", "16px"),
    ] {
        style.set_property(property, value)?;
    }
    let previous = document.active_element();
    body.append_child(&field)?;
    let options = web_sys::FocusOptions::new();
    options.set_prevent_scroll(true);
    let copied = (|| {
        field.focus_with_options(&options)?;
        field.select();
        // iOS selects nothing with `select()` alone.
        let length = u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX);
        field.set_selection_range(0, length)?;
        document.exec_command("copy")
    })();
    field.remove();
    if let Some(previous) = previous
        && let Some(previous) = previous.dyn_ref::<web_sys::HtmlElement>()
    {
        previous.focus_with_options(&options)?;
    }
    copied
}
