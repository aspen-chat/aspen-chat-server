//! What CEF asks of a view's browser, answered here: how it is drawn, what it may load and open,
//! and the permissions, dialogs, downloads, and menus it is refused.

use crate::views::{self, Shared};
use crate::{outbox, shell};
use aspen_browser_protocol::{Cursor, Event, Rect};
use cef::rc::Rc as _;
use cef::sys::cef_cursor_type_t;
use cef::{
    Browser, BrowserSettings, CefString, Client, ContextMenuHandler, ContextMenuParams, CursorInfo,
    CursorType, DialogHandler, DictionaryValue, DisplayHandler, DownloadHandler, Errorcode,
    FileDialogCallback, FileDialogMode, FocusHandler, FocusSource, Frame, ImplClient,
    ImplContextMenuHandler, ImplDialogHandler, ImplDisplayHandler, ImplDownloadHandler,
    ImplFileDialogCallback, ImplFocusHandler, ImplFrame, ImplJsdialogCallback, ImplJsdialogHandler,
    ImplLifeSpanHandler, ImplLoadHandler, ImplMediaAccessCallback, ImplMenuModel,
    ImplPermissionHandler, ImplPermissionPromptCallback, ImplRenderHandler, ImplRequest,
    ImplRequestHandler, ImplRunContextMenuCallback, JsdialogCallback, JsdialogHandler,
    JsdialogType, LifeSpanHandler, LoadHandler, LogSeverity, MediaAccessCallback, MenuModel,
    PaintElementType, PermissionHandler, PermissionPromptCallback, PermissionRequestResult,
    PopupFeatures, RenderHandler, Request, RequestHandler, ResourceRequestHandler,
    RunContextMenuCallback, ScreenInfo, TerminationStatus, WindowInfo, WindowOpenDisposition,
    WrapClient, WrapContextMenuHandler, WrapDialogHandler, WrapDisplayHandler, WrapDownloadHandler,
    WrapFocusHandler, WrapJsdialogHandler, WrapLifeSpanHandler, WrapLoadHandler,
    WrapPermissionHandler, WrapRenderHandler, WrapRequestHandler,
};
use std::os::raw::c_int;
use std::sync::Arc;

/// The platform's cursor, as `DisplayHandler::on_cursor_change` hands it over; `cef` names it on
/// Linux and Windows but not on macOS.
#[cfg(not(target_os = "macos"))]
use cef::CursorHandle;
#[cfg(target_os = "macos")]
type CursorHandle = *mut u8;

/// The client of `shared`'s view's browser.
pub fn build(shared: Arc<Shared>) -> Client {
    ViewClient::new(shared)
}

cef::wrap_client! {
    struct ViewClient {
        shared: Arc<Shared>,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(Draw::new(self.shared.view))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Lifetime::new(self.shared.view))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loading::new(self.shared.view))
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(Display::new(self.shared.view))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Navigation::new(self.shared.clone()))
        }

        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(Focus::new(self.shared.view))
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Refuse::new())
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            Some(NoDialogs::new())
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            Some(NoScriptDialogs::new())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(NoDownloads::new())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(NoMenu::new())
        }
    }
}

cef::wrap_render_handler! {
    struct Draw {
        view: u64,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut cef::Rect>) {
            let (width, height) = views::layout(self.view).map_or((1, 1), |(w, h, _)| (w, h));
            if let Some(rect) = rect {
                *rect = cef::Rect { x: 0, y: 0, width, height };
            }
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> c_int {
            let (Some(screen_info), Some((width, height, scale))) =
                (screen_info, views::layout(self.view))
            else {
                return 0;
            };
            let rect = cef::Rect { x: 0, y: 0, width, height };
            screen_info.device_scale_factor = scale;
            screen_info.rect = rect.clone();
            screen_info.available_rect = rect;
            1
        }

        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: c_int) {
            if show == 0 {
                views::popup_closed(self.view);
            }
        }

        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&cef::Rect>) {
            if let Some(rect) = rect {
                views::popup_moved(self.view, rect.clone());
            }
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[cef::Rect]>,
            buffer: *const u8,
            width: c_int,
            height: c_int,
        ) {
            let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
                return;
            };
            if buffer.is_null() || width == 0 || height == 0 {
                return;
            }
            // SAFETY: CEF hands a buffer of `width * height` BGRA pixels, valid for this call.
            let pixels = unsafe {
                std::slice::from_raw_parts(buffer, width as usize * height as usize * 4)
            };
            views::painted(self.view, type_, pixels, width, height);
        }

        fn start_dragging(
            &self,
            _browser: Option<&mut Browser>,
            _drag_data: Option<&mut cef::DragData>,
            _allowed_ops: cef::DragOperationsMask,
            _x: c_int,
            _y: c_int,
        ) -> c_int {
            // Nothing is dragged out of a page: the drag is cancelled.
            0
        }

        fn on_ime_composition_range_changed(
            &self,
            _browser: Option<&mut Browser>,
            _selected_range: Option<&cef::Range>,
            character_bounds: Option<&[cef::Rect]>,
        ) {
            let Some(bounds) = character_bounds.and_then(enclosing) else {
                return;
            };
            outbox::send(Event::Composition { view: self.view, bounds });
        }
    }
}

/// The rectangle around every one of `rects`, or `None` for none.
fn enclosing(rects: &[cef::Rect]) -> Option<Rect> {
    let first = rects.first()?;
    let (mut left, mut top) = (first.x, first.y);
    let (mut right, mut bottom) = (first.x + first.width, first.y + first.height);
    for rect in &rects[1..] {
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.x + rect.width);
        bottom = bottom.max(rect.y + rect.height);
    }
    Some(Rect {
        x: left as f32,
        y: top as f32,
        width: (right - left) as f32,
        height: (bottom - top) as f32,
    })
}

cef::wrap_life_span_handler! {
    struct Lifetime {
        view: u64,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            open_outside(self.view, target_url, user_gesture);
            // No window is ever made here.
            1
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            views::closed(browser);
        }
    }
}

/// Asks the app to open `url` in the system's browser, if a person's gesture asked for it and it
/// is a web page: `http` or `https`, read whole.
fn open_outside(view: u64, url: Option<&CefString>, user_gesture: c_int) {
    if user_gesture == 0 {
        return;
    }
    let Some(url) = url.and_then(|url| url::Url::parse(&url.to_string()).ok()) else {
        return;
    };
    if matches!(url.scheme(), "http" | "https") {
        outbox::send(Event::OpenUrl {
            view,
            url: url.into(),
        });
    }
}

cef::wrap_load_handler! {
    struct Loading {
        view: u64,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: c_int,
            _can_go_back: c_int,
            _can_go_forward: c_int,
        ) {
            outbox::send(Event::Loading { view: self.view, loading: is_loading != 0 });
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            _failed_url: Option<&CefString>,
        ) {
            // A page in the shell's frame that fails shows Chromium's error page there, as it would
            // in the web client; only the shell failing leaves nothing to show.
            if frame.is_none_or(|frame| frame.is_main() == 0) {
                return;
            }
            let code = error_code.get_raw();
            // A navigation of the shell refused (`on_before_browse`) ends as aborted.
            if code == cef::sys::cef_errorcode_t::ERR_ABORTED as i32 {
                return;
            }
            outbox::send(Event::LoadFailed {
                view: self.view,
                code,
                text: error_text.map(ToString::to_string).unwrap_or_default(),
            });
        }
    }
}

cef::wrap_display_handler! {
    struct Display {
        view: u64,
    }

    impl DisplayHandler {
        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: CursorHandle,
            type_: CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> c_int {
            outbox::send(Event::Cursor { view: self.view, cursor: cursor(type_) });
            // The app draws the cursor; there is no window here for CEF to set it on.
            1
        }

        fn on_fullscreen_mode_change(&self, _browser: Option<&mut Browser>, fullscreen: c_int) {
            outbox::send(Event::FullScreen { view: self.view, full: fullscreen != 0 });
        }

        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            message: Option<&CefString>,
            source: Option<&CefString>,
            line: c_int,
        ) -> c_int {
            // What the shell's own scripts report is the helper's to log; what an embedded page
            // logs is its own business.
            let source = source.map(CefString::to_string).unwrap_or_default();
            if shell::is_shell(&source) {
                let message = message.map(CefString::to_string).unwrap_or_default();
                eprintln!("aspen-browser: the shell of view {} says at {line}: {message}", self.view);
            }
            1
        }
    }
}

/// The cursor the app shows for CEF's `kind`.
fn cursor(kind: CursorType) -> Cursor {
    match cef_cursor_type_t::from(kind) {
        cef_cursor_type_t::CT_POINTER => Cursor::Default,
        cef_cursor_type_t::CT_CROSS => Cursor::Crosshair,
        cef_cursor_type_t::CT_HAND => Cursor::Pointer,
        cef_cursor_type_t::CT_IBEAM => Cursor::Text,
        cef_cursor_type_t::CT_WAIT => Cursor::Wait,
        cef_cursor_type_t::CT_HELP => Cursor::Help,
        cef_cursor_type_t::CT_EASTRESIZE => Cursor::ResizeEast,
        cef_cursor_type_t::CT_NORTHRESIZE => Cursor::ResizeNorth,
        cef_cursor_type_t::CT_NORTHEASTRESIZE | cef_cursor_type_t::CT_SOUTHWESTRESIZE => {
            Cursor::ResizeNorthEastSouthWest
        }
        cef_cursor_type_t::CT_NORTHWESTRESIZE | cef_cursor_type_t::CT_SOUTHEASTRESIZE => {
            Cursor::ResizeNorthWestSouthEast
        }
        cef_cursor_type_t::CT_SOUTHRESIZE => Cursor::ResizeSouth,
        cef_cursor_type_t::CT_WESTRESIZE => Cursor::ResizeWest,
        cef_cursor_type_t::CT_NORTHSOUTHRESIZE => Cursor::ResizeNorthSouth,
        cef_cursor_type_t::CT_EASTWESTRESIZE => Cursor::ResizeEastWest,
        cef_cursor_type_t::CT_NORTHEASTSOUTHWESTRESIZE => Cursor::ResizeNorthEastSouthWest,
        cef_cursor_type_t::CT_NORTHWESTSOUTHEASTRESIZE => Cursor::ResizeNorthWestSouthEast,
        cef_cursor_type_t::CT_COLUMNRESIZE => Cursor::ResizeColumn,
        cef_cursor_type_t::CT_ROWRESIZE => Cursor::ResizeRow,
        cef_cursor_type_t::CT_MOVE => Cursor::Move,
        cef_cursor_type_t::CT_VERTICALTEXT => Cursor::VerticalText,
        cef_cursor_type_t::CT_CELL => Cursor::Cell,
        cef_cursor_type_t::CT_CONTEXTMENU => Cursor::ContextMenu,
        cef_cursor_type_t::CT_ALIAS => Cursor::Alias,
        cef_cursor_type_t::CT_PROGRESS => Cursor::Progress,
        cef_cursor_type_t::CT_NODROP => Cursor::NoDrop,
        cef_cursor_type_t::CT_COPY => Cursor::Copy,
        cef_cursor_type_t::CT_NONE => Cursor::None,
        cef_cursor_type_t::CT_NOTALLOWED => Cursor::NotAllowed,
        cef_cursor_type_t::CT_ZOOMIN => Cursor::ZoomIn,
        cef_cursor_type_t::CT_ZOOMOUT => Cursor::ZoomOut,
        cef_cursor_type_t::CT_GRAB => Cursor::Grab,
        cef_cursor_type_t::CT_GRABBING => Cursor::Grabbing,
        // Panning (a middle click's autoscroll), a page's own picture, and a drag's: an arrow is
        // what the app can draw, and CEF's list can grow in a release this was not written for.
        _ => Cursor::Default,
    }
}

cef::wrap_request_handler! {
    struct Navigation {
        shared: Arc<Shared>,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: c_int,
            _is_redirect: c_int,
        ) -> c_int {
            // The main frame holds the shell and nothing else; the page in its iframe may go
            // where it likes, as it may in the web client.
            let main = frame.is_none_or(|frame| frame.is_main() != 0);
            let url = request.map(|request| CefString::from(&request.url()).to_string());
            let shell = url.is_some_and(|url| url == shell::url(self.shared.view));
            i32::from(main && !shell)
        }

        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: c_int,
        ) -> c_int {
            open_outside(self.shared.view, target_url, user_gesture);
            1
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _is_navigation: c_int,
            _is_download: c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            let url = CefString::from(&request?.url()).to_string();
            shell::is_shell(&url).then(|| shell::requests(self.shared.clone()))
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: c_int,
            _error_string: Option<&CefString>,
        ) {
            outbox::send(Event::Crashed { view: self.shared.view });
        }
    }
}

cef::wrap_focus_handler! {
    struct Focus {
        view: u64,
    }

    impl FocusHandler {
        fn on_take_focus(&self, _browser: Option<&mut Browser>, next: c_int) {
            outbox::send(Event::FocusOut { view: self.view, forward: next != 0 });
        }

        fn on_set_focus(&self, _browser: Option<&mut Browser>, _source: FocusSource) -> c_int {
            0
        }
    }
}

cef::wrap_permission_handler! {
    struct Refuse {}

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> c_int {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

cef::wrap_dialog_handler! {
    struct NoDialogs {}

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut cef::CefStringList>,
            _accept_extensions: Option<&mut cef::CefStringList>,
            _accept_descriptions: Option<&mut cef::CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> c_int {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}

cef::wrap_jsdialog_handler! {
    struct NoScriptDialogs {}

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            _dialog_type: JsdialogType,
            _message_text: Option<&CefString>,
            _default_prompt_text: Option<&CefString>,
            _callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut c_int>,
        ) -> c_int {
            // `alert`, `confirm`, and `prompt` answer at once, as if dismissed.
            if let Some(suppress) = suppress_message {
                *suppress = 1;
            }
            0
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> c_int {
            // A page asking to be kept open is closed anyway: the app decides when a view goes.
            if let Some(callback) = callback {
                callback.cont(1, None);
            }
            1
        }
    }
}

cef::wrap_download_handler! {
    struct NoDownloads {}

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> c_int {
            0
        }
    }
}

cef::wrap_context_menu_handler! {
    struct NoMenu {}

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                model.clear();
            }
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> c_int {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
    }
}
