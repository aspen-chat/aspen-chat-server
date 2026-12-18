//! What the web build's driver (`drive/`) asks the app and a person does not. Everything else the
//! driver does as a person would, through the page's pointer and keys.

use gpui_kit::*;
use std::cell::RefCell;
use wasm_bindgen::prelude::*;

thread_local! {
    static WINDOW: RefCell<Option<(AnyWindowHandle, AsyncApp)>> = const { RefCell::new(None) };
}

/// Lets the driver ask `window`, which builds its accessibility tree from now on.
pub fn attach(window: &mut Window, cx: &mut App) {
    window.build_a11y_tree();
    WINDOW.set(Some((window.window_handle(), cx.to_async())));
}

/// The accessibility tree of the last frame drawn, as GPUI's debug JSON: each node's role, name,
/// states, and bounds in physical pixels. `undefined` before the first frame.
#[wasm_bindgen]
pub fn accessibility_tree() -> Option<String> {
    let (window, mut cx) = WINDOW.with_borrow(Clone::clone)?;
    window
        .update(&mut cx, |_, window, _| window.debug_a11y_tree_json())
        .ok()
        .flatten()
}

/// Fails as a defect in the app would, while it is drawing.
#[wasm_bindgen]
pub fn panic_in_drawing() {
    let Some((window, mut cx)) = WINDOW.with_borrow(Clone::clone) else {
        return;
    };
    let _ = window.update(&mut cx, |_, _, _| panic!("the driver asked for a panic"));
}
