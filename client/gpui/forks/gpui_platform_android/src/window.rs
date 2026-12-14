//! The one window of an Android app: the activity's `ANativeWindow` and a wgpu renderer on it.
//!
//! `WindowShared` is the state both sides see: the platform's event loop feeds it lifecycle,
//! geometry and input; GPUI reaches it through the `AndroidWindow` it owns. The native surface
//! comes and goes with the activity (backgrounding, rotation on some devices), the renderer's
//! device, pipelines and glyph atlas outlive it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use android_activity::{AndroidApp, input::TextInputState};
use anyhow::{Context as _, Result};
use futures::channel::oneshot;
use gpui::{
    BackGestureEvent, BackGesturePhase, Bounds, Capslock, DevicePixels, DispatchEventResult,
    FrameRequestSource, GpuSpecs, Modifiers, Pixels, PlatformAtlas, PlatformDisplay, PlatformInput,
    PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel, RequestFrameOptions,
    Scene, Size, TextInputConfiguration, TextInputStateChange, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowInsets, WindowVisibility, px,
};
use gpui_renderer_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use raw_window_handle as rwh;

use crate::{
    a11y::Accessibility, // Aspen fork
    back,                // Aspen fork
    callback_slot::CallbackSlot,
    display,
    ime::ImeBridge,
    insets,
    keys,
    platform::appearance_of,
    raw_window::RawWindow,
    touch::TouchTracker,
};

pub(crate) struct WindowShared {
    app: AndroidApp,
    gpu_context: GpuContext,
    renderer: RefCell<WgpuRenderer>,
    /// The surface's window, `None` between `TerminateWindow` and the next `InitWindow`.
    native: RefCell<Option<RawWindow>>,
    display: Rc<dyn PlatformDisplay>,
    bounds: Cell<Bounds<Pixels>>,
    scale: Cell<f32>,
    insets: RefCell<WindowInsets>,
    visibility: Cell<WindowVisibility>,
    active: Cell<bool>,
    last_touch: Cell<Point<Pixels>>,
    touches: RefCell<TouchTracker>,
    input_handler: CallbackSlot<PlatformInputHandler>,
    ime: ImeBridge,
    a11y: Accessibility, // Aspen fork
    // Aspen fork: whether an element claimed the back gesture under way, `None` between gestures.
    back_claimed: Cell<Option<bool>>,
    frame_wanted: Cell<bool>,
    force_next_frame: Cell<bool>,
    request_frame: CallbackSlot<Box<dyn FnMut(RequestFrameOptions)>>,
    input: CallbackSlot<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    active_status: CallbackSlot<Box<dyn FnMut(bool)>>,
    visibility_changed: CallbackSlot<Box<dyn FnMut(WindowVisibility)>>,
    resize: CallbackSlot<Box<dyn FnMut(Size<Pixels>, f32)>>,
    appearance_changed: CallbackSlot<Box<dyn FnMut()>>,
    insets_changed: CallbackSlot<Box<dyn FnMut(WindowInsets)>>,
    close: CallbackSlot<Box<dyn FnOnce()>>,
}

impl WindowShared {
    /// Opens the window on the activity's current native window.
    pub(crate) fn new(app: AndroidApp, display: Rc<dyn PlatformDisplay>) -> Result<Rc<Self>> {
        let native = app
            .native_window()
            .context("the activity has no native window to draw on")?;
        let raw = RawWindow(native);
        let scale = display::scale_factor(&app);
        let size = physical_size(&raw);

        let gpu_context = GpuContext::default();
        let renderer = WgpuRenderer::new(
            gpu_context.clone(),
            &raw,
            WgpuSurfaceConfig {
                size,
                transparent: false,
                preferred_present_mode: None,
            },
            None,
        )?;
        if let Some(specs) = renderer.gpu_specs() {
            log::info!("gpu: {specs:?}");
        }

        let shared = Rc::new(Self {
            ime: ImeBridge::new(app.clone()),
            app,
            gpu_context,
            renderer: RefCell::new(renderer),
            native: RefCell::new(Some(raw)),
            display,
            bounds: Cell::new(logical_bounds(size, scale)),
            scale: Cell::new(scale),
            insets: RefCell::default(),
            visibility: Cell::new(WindowVisibility::Visible),
            active: Cell::new(true),
            last_touch: Cell::new(Point::default()),
            touches: RefCell::default(),
            input_handler: CallbackSlot::default(),
            a11y: Accessibility::default(), // Aspen fork
            back_claimed: Cell::new(None),  // Aspen fork
            frame_wanted: Cell::new(true),
            force_next_frame: Cell::new(false),
            request_frame: CallbackSlot::default(),
            input: CallbackSlot::default(),
            active_status: CallbackSlot::default(),
            visibility_changed: CallbackSlot::default(),
            resize: CallbackSlot::default(),
            appearance_changed: CallbackSlot::default(),
            insets_changed: CallbackSlot::default(),
            close: CallbackSlot::default(),
        });
        *shared.insets.borrow_mut() = shared.compute_insets();
        Ok(shared)
    }

    pub(crate) fn frame_wanted(&self) -> bool {
        self.frame_wanted.get() && self.visibility.get().is_visible()
    }

    /// Asks the event loop for a frame; GPUI's frame callback decides whether it draws.
    fn want_frame(&self) {
        self.frame_wanted.set(true);
    }

    /// Delivers a frame request to GPUI.
    pub(crate) fn run_frame(&self) {
        self.frame_wanted.set(false);
        if !self.visibility.get().is_visible() {
            return;
        }
        let forced = self.force_next_frame.replace(false);
        self.request_frame.with(|callback| {
            callback(RequestFrameOptions {
                require_presentation: forced,
                force_render: forced,
                signal_at: None,
                signal_source: FrameRequestSource::LocalSchedule,
            })
        });
    }

    // Input

    /// Sends an event to GPUI and returns how it was handled, `None` while no window callback
    /// is registered.
    fn dispatch(&self, event: PlatformInput) -> Option<DispatchEventResult> {
        self.input.with(|callback| callback(event))
    }

    pub(crate) fn handle_motion(&self, event: &android_activity::input::MotionEvent<'_>) {
        let scale = self.scale.get();
        let events = self.touches.borrow_mut().translate(event, scale);
        for touch in events {
            self.last_touch.set(touch.position);
            self.dispatch(PlatformInput::Touch(touch));
        }
    }

    /// The soft keyboard changed the focused field's text, selection or composition.
    pub(crate) fn handle_text_event(&self, event: &TextInputState) {
        self.ime.handle_text_event(&self.input_handler, event);
    }

    /// The soft keyboard's action key (done, go, next, ...), as the key a hardware keyboard has.
    pub(crate) fn handle_text_action(&self, action: android_activity::input::TextInputAction) {
        for event in keys::editor_action(action) {
            self.dispatch(event);
        }
    }

    /// Applies what GPUI's text input notifications recorded; the event loop calls it between
    /// window updates.
    pub(crate) fn flush_text_input(&self) {
        self.ime.flush(&self.input_handler);
    }

    pub(crate) fn handle_key(&self, event: PlatformInput) -> bool {
        self.dispatch(event).is_some_and(|result| !result.propagate)
    }

    /// Aspen fork: a step of back (`back.rs`), as GPUI's back gesture at the window's center. The
    /// element there that listens with `on_back_gesture` claims the gesture when it starts and
    /// receives its other steps. A committed back with no gesture before it (the key or the
    /// button) starts and commits at once. Returns whether a committed back went unclaimed, which
    /// Android then takes.
    pub(crate) fn handle_back(&self, step: back::Step) -> bool {
        let size = self.bounds.get().size;
        let start_position = Point::new(size.width / 2.0, size.height / 2.0);
        let back = |phase, progress| {
            PlatformInput::BackGesture(BackGestureEvent {
                phase,
                start_position,
                progress,
            })
        };
        let start = |progress| {
            self.dispatch(back(BackGesturePhase::Started, progress))
                .is_some_and(|result| result.default_prevented)
        };
        match step {
            back::Step::Started(progress) => {
                self.back_claimed.set(Some(start(progress)));
                false
            }
            back::Step::Progressed(progress) => {
                if self.back_claimed.get() == Some(true) {
                    self.dispatch(back(BackGesturePhase::Progressed, progress));
                }
                false
            }
            back::Step::Cancelled => {
                if self.back_claimed.take() == Some(true) {
                    self.dispatch(back(BackGesturePhase::Cancelled, 0.0));
                }
                false
            }
            back::Step::Committed => {
                let claimed = self.back_claimed.take().unwrap_or_else(|| start(0.0));
                if claimed {
                    self.dispatch(back(BackGesturePhase::Committed, 1.0));
                }
                !claimed
            }
        }
    }

    // Lifecycle and geometry, called by the event loop

    /// `InitWindow`: a new native window after the previous one was terminated.
    pub(crate) fn surface_created(&self) {
        let Some(native) = self.app.native_window() else {
            return;
        };
        let raw = RawWindow(native);
        let size = physical_size(&raw);
        let instance = match self.gpu_context.borrow().as_ref() {
            Some(context) => context.instance.clone(),
            None => {
                log::error!("the GPU context is gone, cannot recreate the surface");
                return;
            }
        };
        let result = self.renderer.borrow_mut().replace_surface(
            &raw,
            WgpuSurfaceConfig {
                size,
                transparent: false,
                preferred_present_mode: None,
            },
            &instance,
        );
        if let Err(error) = result {
            log::error!("failed to recreate the surface: {error:#}");
            return;
        }
        *self.native.borrow_mut() = Some(raw);
        self.apply_geometry(size);
        self.set_visibility(WindowVisibility::Visible);
        self.force_next_frame.set(true);
        self.want_frame();
    }

    /// `TerminateWindow`: the native window is going away; the surface must not outlive it.
    pub(crate) fn surface_destroyed(&self) {
        let cancelled = self.touches.borrow_mut().cancel_all(self.last_touch.get());
        for touch in cancelled {
            self.dispatch(PlatformInput::Touch(touch));
        }
        self.renderer.borrow_mut().unconfigure_surface();
        self.native.borrow_mut().take();
        self.set_visibility(WindowVisibility::Hidden);
    }

    /// Size, density, insets or theme may have changed.
    pub(crate) fn geometry_changed(&self) {
        let size = self.native.borrow().as_ref().map(physical_size);
        if let Some(size) = size {
            self.apply_geometry(size);
        }
        let insets = self.compute_insets();
        if *self.insets.borrow() != insets {
            *self.insets.borrow_mut() = insets.clone();
            self.insets_changed.with(|callback| callback(insets));
            self.want_frame();
        }
        self.appearance_changed.with(|callback| callback());
    }

    fn apply_geometry(&self, size: Size<DevicePixels>) {
        let scale = display::scale_factor(&self.app);
        let bounds = logical_bounds(size, scale);
        if bounds == self.bounds.get() && scale == self.scale.get() {
            return;
        }
        self.renderer.borrow_mut().update_drawable_size(size);
        self.bounds.set(bounds);
        self.scale.set(scale);
        self.resize.with(|callback| callback(bounds.size, scale));
        self.force_next_frame.set(true);
        self.want_frame();
    }

    /// The system bars, display cutout and keyboard, asked from the activity. The surface covers
    /// the whole screen (the activity lays out edge to edge), so these are what the app has to keep
    /// its content out of; they are not applied to the viewport.
    fn compute_insets(&self) -> WindowInsets {
        insets::query(&self.app, self.scale.get()).unwrap_or_else(|| self.insets.borrow().clone())
    }

    pub(crate) fn set_active(&self, active: bool) {
        if self.active.replace(active) != active {
            self.active_status.with(|callback| callback(active));
            self.want_frame();
        }
    }

    fn set_visibility(&self, visibility: WindowVisibility) {
        if self.visibility.replace(visibility) != visibility {
            self.visibility_changed
                .with(|callback| callback(visibility));
        }
    }

    /// `RedrawNeeded` and activity resume: present the current content again.
    pub(crate) fn request_redraw(&self) {
        self.force_next_frame.set(true);
        self.want_frame();
    }

    /// The activity is being destroyed.
    pub(crate) fn close(&self) {
        if let Some(callback) = self.close.take() {
            callback();
        }
    }
}

/// The surface's size in physical pixels.
fn physical_size(window: &RawWindow) -> Size<DevicePixels> {
    Size {
        width: DevicePixels(window.0.width()),
        height: DevicePixels(window.0.height()),
    }
}

fn logical_bounds(size: Size<DevicePixels>, scale: f32) -> Bounds<Pixels> {
    Bounds {
        origin: Point::default(),
        size: Size {
            width: px(size.width.0 as f32 / scale),
            height: px(size.height.0 as f32 / scale),
        },
    }
}

pub(crate) struct AndroidWindow {
    shared: Rc<WindowShared>,
}

impl AndroidWindow {
    pub(crate) fn new(shared: Rc<WindowShared>) -> Self {
        Self { shared }
    }
}

impl Drop for AndroidWindow {
    fn drop(&mut self) {
        // Release the surface before the native window can go away.
        self.shared.renderer.borrow_mut().destroy();
    }
}

impl rwh::HasWindowHandle for AndroidWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let native = self.shared.native.borrow();
        let window = native.as_ref().ok_or(rwh::HandleError::Unavailable)?;
        let handle = rwh::AndroidNdkWindowHandle::new(window.0.ptr().cast());
        // Safety: the pointer is the activity's window, valid until `TerminateWindow`, which the
        // platform handles before the window is released; callers only use the handle briefly.
        Ok(unsafe { rwh::WindowHandle::borrow_raw(handle.into()) })
    }
}

impl rwh::HasDisplayHandle for AndroidWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::android())
    }
}

impl PlatformWindow for AndroidWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.shared.bounds.get()
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.shared.bounds.get())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.shared.bounds.get().size
    }

    // The activity's window is always the whole screen.
    fn resize(&mut self, _size: Size<Pixels>) {}

    fn scale_factor(&self) -> f32 {
        self.shared.scale.get()
    }

    fn appearance(&self) -> WindowAppearance {
        appearance_of(&self.shared.app)
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.shared.display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.shared.last_touch.get()
    }

    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }

    fn capslock(&self) -> Capslock {
        Capslock::default()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.shared.input_handler.set(input_handler);
        // Aspen fork: see `ImeBridge::input_handler_set`.
        self.shared.ime.input_handler_set();
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.shared.input_handler.take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }

    fn activate(&self) {}

    fn is_active(&self) -> bool {
        self.shared.active.get()
    }

    fn visibility(&self) -> WindowVisibility {
        self.shared.visibility.get()
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_title(&mut self, _title: &str) {}

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {}

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        // Weak: the waker lives in GPUI's invalidator, which the frame callback also holds.
        let shared = Rc::downgrade(&self.shared);
        Some(Rc::new(move || {
            if let Some(shared) = shared.upgrade() {
                shared.want_frame();
            }
        }))
    }

    fn schedule_frame(&self) {
        self.shared.want_frame();
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.shared.request_frame.set(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.shared.input.set(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.shared.active_status.set(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.shared.visibility_changed.set(callback);
    }

    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.shared.resize.set(callback);
    }

    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}

    fn on_display_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn on_should_close(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_hit_test_window_control(
        &self,
        _callback: Box<dyn FnMut() -> Option<gpui::WindowControlArea>>,
    ) {
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.shared.close.set(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.shared.appearance_changed.set(callback);
    }

    fn draw(&self, scene: &Scene) {
        let mut renderer = self.shared.renderer.borrow_mut();
        if renderer.device_lost() {
            let native = self.shared.native.borrow().clone();
            if let Some(native) = native {
                if let Err(error) = renderer.recover(&native) {
                    log::warn!("GPU recovery failed, retrying on the next frame: {error:#}");
                }
            }
            self.shared.force_next_frame.set(true);
            self.shared.want_frame();
            return;
        }
        if !renderer.draw(scene) {
            log::debug!("a frame was not presented");
        }
        if renderer.needs_redraw() {
            self.shared.force_next_frame.set(true);
            self.shared.want_frame();
        }
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.shared.renderer.borrow().sprite_atlas().clone()
    }

    // Subpixel text assumes a fixed pixel grid; phones rotate and use OLED panels.
    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.shared.renderer.borrow().gpu_specs()
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}

    fn insets(&self) -> WindowInsets {
        self.shared.insets.borrow().clone()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.shared.insets_changed.set(callback);
    }

    fn show_soft_keyboard(&self) {
        self.shared.app.show_soft_input(true);
    }

    fn hide_soft_keyboard(&self) {
        self.shared.app.hide_soft_input(false);
    }

    // Aspen fork: see `crate::a11y`.
    fn a11y_init(&self, callbacks: gpui::A11yCallbacks) {
        self.shared.a11y.init(&self.shared.app, callbacks);
    }

    // Aspen fork: see `crate::a11y`.
    fn a11y_tree_update(&self, tree_update: accesskit::TreeUpdate) {
        self.shared.a11y.update(tree_update);
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.shared.ime.state_changed(change);
    }

    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.shared.ime.set_configuration(configuration);
    }
}
