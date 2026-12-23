//! Cross-platform headless app context for tests that need real text shaping.
//!
//! This replaces the macOS-only `HeadlessMetalAppContext` with a platform-neutral
//! implementation backed by `TestPlatform`. Tests supply a real `PlatformTextSystem`
//! (e.g. `DirectWriteTextSystem` on Windows, `AppleTextSystem` on macOS) to get
//! accurate glyph measurements while keeping everything else deterministic.
//!
//! Optionally, a renderer factory can be provided to enable real GPU rendering
//! and screenshot capture via [`HeadlessAppContext::capture_screenshot`].

use crate::{
    AnyView, AnyWindowHandle, App, AppCell, AppContext, AssetSource, BackgroundExecutor, Bounds,
    Context, Entity, EntityId, ForegroundExecutor, Global, Pixels, PlatformHeadlessRenderer,
    PlatformInput, PlatformTextSystem, Pointers, Render, Reservation, Size, SystemNotification,
    SystemNotificationResponse, Task, TestDispatcher, TestPlatform, TextSystem, Window,
    WindowBounds, WindowHandle, WindowOptions,
    app::{GpuiBorrow, GpuiMode, test_context::test_window},
};
use anyhow::Result;
use image::RgbaImage;
use std::{future::Future, rc::Rc, sync::Arc, time::Duration};

/// A cross-platform headless app context for tests that need real text shaping.
///
/// Unlike the old `HeadlessMetalAppContext`, this works on any platform. It uses
/// `TestPlatform` for deterministic scheduling and accepts a pluggable
/// `PlatformTextSystem` so tests get real glyph measurements.
///
/// # Usage
///
/// ```ignore
/// let text_system = Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("fallback"));
/// let mut cx = HeadlessAppContext::with_platform(
///     text_system,
///     Arc::new(Assets),
///     || gpui_platform::current_headless_renderer(),
/// );
/// ```
pub struct HeadlessAppContext {
    /// The underlying app cell.
    pub app: Rc<AppCell>,
    /// The background executor for running async tasks.
    pub background_executor: BackgroundExecutor,
    /// The foreground executor for running tasks on the main thread.
    pub foreground_executor: ForegroundExecutor,
    dispatcher: TestDispatcher,
    text_system: Arc<TextSystem>,
    /// Aspen fork: the platform, whose system notifications a test reads and answers and whose
    /// opened pages a driver reads (`opened_url`).
    platform: Rc<TestPlatform>,
}

impl HeadlessAppContext {
    /// Creates a new headless app context with the given text system.
    pub fn new(platform_text_system: Arc<dyn PlatformTextSystem>) -> Self {
        Self::with_platform(platform_text_system, Arc::new(()), || Ok(None))
    }

    /// Creates a new headless app context with a custom text system and asset source.
    pub fn with_asset_source(
        platform_text_system: Arc<dyn PlatformTextSystem>,
        asset_source: Arc<dyn AssetSource>,
    ) -> Self {
        Self::with_platform(platform_text_system, asset_source, || Ok(None))
    }

    /// Creates a new headless app context with the given text system, asset source,
    /// and an optional renderer factory for screenshot support.
    pub fn with_platform(
        platform_text_system: Arc<dyn PlatformTextSystem>,
        asset_source: Arc<dyn AssetSource>,
        renderer_factory: impl Fn() -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> + 'static,
    ) -> Self {
        let seed = std::env::var("SEED")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        let dispatcher = TestDispatcher::new(seed);
        let arc_dispatcher = Arc::new(dispatcher.clone());
        let background_executor = BackgroundExecutor::new(arc_dispatcher.clone());
        let foreground_executor = ForegroundExecutor::new(arc_dispatcher);

        let renderer_factory: Box<dyn Fn() -> Result<Option<Box<dyn PlatformHeadlessRenderer>>>> =
            Box::new(renderer_factory);
        let platform = TestPlatform::with_platform(
            background_executor.clone(),
            foreground_executor.clone(),
            platform_text_system.clone(),
            Some(renderer_factory),
        );

        let text_system = Arc::new(TextSystem::new(platform_text_system));
        let http_client = http_client::FakeHttpClient::with_404_response();
        let app = App::new_app(platform.clone(), asset_source, http_client);
        app.borrow_mut().mode = GpuiMode::test();

        Self {
            app,
            background_executor,
            foreground_executor,
            dispatcher,
            text_system,
            platform,
        }
    }

    /// Aspen fork: every system notification shown so far, in order, as `TestAppContext` has
    /// them. The test platform shows none until the app has an identity (`set_app_identity`).
    pub fn shown_system_notifications(&self) -> Vec<SystemNotification> {
        self.platform.shown_system_notifications()
    }

    /// Aspen fork: the system notifications still showing, one per tag (the latest shown under
    /// it), those dismissed since taken away.
    pub fn delivered_system_notifications(&self) -> Vec<SystemNotification> {
        self.platform.delivered_system_notifications()
    }

    /// Aspen fork: answers a system notification as the user clicking it would.
    pub fn simulate_system_notification_response(&self, response: SystemNotificationResponse) {
        self.platform
            .simulate_system_notification_response(response);
    }

    /// Aspen fork: the page the app last opened in the system browser (`App::open_url`).
    pub fn opened_url(&self) -> Option<String> {
        self.platform.opened_url.borrow().clone()
    }

    /// Aspen fork: the file the app last opened with the system's application for it
    /// (`App::open_with_system`).
    pub fn opened_path(&self) -> Option<std::path::PathBuf> {
        self.platform.opened_path.borrow().clone()
    }

    /// Aspen fork: whether the app has asked for files or folders (`App::prompt_for_paths`) and
    /// waits for an answer, as `TestAppContext` has it.
    pub fn did_prompt_for_paths(&self) -> bool {
        self.platform.did_prompt_for_paths()
    }

    /// Aspen fork: answers the earliest prompt for paths with what `select_paths` returns from its
    /// options, as the user picking those files would (`None` is cancelling).
    pub fn simulate_path_prompt_response(
        &self,
        select_paths: impl FnOnce(&crate::PathPromptOptions) -> Option<Vec<std::path::PathBuf>>,
    ) {
        self.platform.simulate_path_prompt_response(select_paths);
    }

    /// Aspen fork: asks the app whether it may quit, as the system does when the user quits it
    /// from macOS's Dock or logs out (`App::on_should_quit`), and answers what it said, as
    /// `TestAppContext` does.
    pub fn simulate_quit_request(&self) -> bool {
        self.platform.simulate_quit_request()
    }

    /// Aspen fork: whether the app holds a quit the system asked for, until it quits
    /// (`App::quit`) or stays (`App::cancel_quit`).
    pub fn quit_is_held(&self) -> bool {
        self.platform.quit_is_held()
    }

    /// Aspen fork: how many times the app has quit (`App::quit`).
    pub fn quit_count(&self) -> usize {
        self.platform.quit_count()
    }

    /// Aspen fork: each window opened from now on, by this context or by the app, is read by
    /// assistive technology from the start, so it writes its accessibility each frame and every
    /// check that writing makes holds over every frame it draws: a debug build panics on a stop
    /// of Tab with no node (`A11y::note_unexposed_stop`). An adapter can still be attached
    /// (`Window::attach_a11y_adapter`).
    pub fn read_accessibility(&self) {
        self.platform.reads_accessibility.set(true);
    }

    /// Aspen fork: the platform says `pointers` are attached from now on, telling the app of the
    /// change as plugging a mouse in or taking it away would (`App::on_pointers_change`).
    pub fn set_pointers(&self, pointers: Pointers) {
        self.platform.set_pointers(pointers);
    }

    /// Opens a window for headless rendering.
    pub fn open_window<V: Render + 'static>(
        &mut self,
        size: Size<Pixels>,
        build_root: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> Result<WindowHandle<V>> {
        use crate::{point, px};

        let bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size,
        };

        let mut cx = self.app.borrow_mut();
        cx.open_window_sync(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                // Aspen fork: shown, as the window it stands for is; the test platform draws it
                // offscreen either way, and starts a window opened unshown as hidden
                // (`PlatformWindow::set_shown`).
                show: true,
                ..Default::default()
            },
            build_root,
        )
    }

    /// Aspen fork: from now on windows are drawn only when a frame is asked of them
    /// ([`HeadlessAppContext::turn`]), as a platform's are, rather than as soon as anything in
    /// them changes, as a test's are.
    pub fn draw_on_frames(&mut self) {
        self.app.borrow_mut().mode = GpuiMode::Production;
    }

    /// Aspen fork: one turn of a platform's loop on the main thread: the tasks ready to run, in a
    /// row, as Linux's loop runs them before it looks at its events again; then `input`; then the
    /// frame `window` asked for, if it did, drawn and submitted. The executor's clock moves
    /// `elapsed` on first. Background tasks run before and between the main thread's, unmeasured:
    /// in the app they have threads of their own. Windows are to draw on frames
    /// ([`HeadlessAppContext::draw_on_frames`]), and `window` to be active, since an inactive
    /// one's frames are spaced out.
    ///
    /// `clock` reads the time spent so far by whatever the caller counts.
    pub fn turn(
        &mut self,
        window: AnyWindowHandle,
        elapsed: Duration,
        input: Vec<PlatformInput>,
        clock: impl Fn() -> Duration,
    ) -> Result<Turn> {
        let mut turn = Turn::default();
        self.dispatcher.scheduler().clock().advance(elapsed);
        loop {
            while self.dispatcher.tick(true) {}
            let started = clock();
            if !self.dispatcher.tick(false) {
                break;
            }
            turn.tasks += clock().saturating_sub(started);
        }
        let started = clock();
        for event in input {
            self.update_window(window, |_, window, cx| window.dispatch_event(event, cx))?;
        }
        turn.input = clock().saturating_sub(started);
        let started = clock();
        test_window(&self.app, window).simulate_scheduled_frame();
        turn.frame = clock().saturating_sub(started);
        Ok(turn)
    }

    /// Runs all pending tasks until parked.
    pub fn run_until_parked(&self) {
        self.dispatcher.run_until_parked();
    }

    /// Simulates the window moving to a display with a different scale factor.
    pub fn simulate_window_scale_factor_change(
        &mut self,
        window: AnyWindowHandle,
        scale_factor: f32,
    ) {
        test_window(&self.app, window).simulate_scale_factor_change(scale_factor);
    }

    /// Aspen fork: simulates the platform resizing the window to `size`, as
    /// `TestAppContext::simulate_window_resize` does.
    pub fn simulate_window_resize(&mut self, window: AnyWindowHandle, size: Size<Pixels>) {
        test_window(&self.app, window).simulate_resize(size);
    }

    /// Aspen fork: simulates the platform changing how the window is decorated, as
    /// `TestAppContext::simulate_window_decorations_change` does: a desktop answering a request
    /// for decorations with the other kind, or drawing none.
    pub fn simulate_window_decorations_change(
        &mut self,
        window: AnyWindowHandle,
        decorations: crate::Decorations,
    ) {
        test_window(&self.app, window).simulate_decorations_change(decorations);
    }

    /// Aspen fork: how many times `window` was asked to start a move (`Window::start_window_move`),
    /// as a title bar pressed and dragged asks.
    pub fn window_moves_started(&self, window: AnyWindowHandle) -> usize {
        test_window(&self.app, window).window_moves_started()
    }

    /// Advances the simulated clock.
    pub fn advance_clock(&self, duration: Duration) {
        self.dispatcher.advance_clock(duration);
    }

    /// Enables parking mode, allowing blocking on real I/O (e.g., async asset loading).
    pub fn allow_parking(&self) {
        self.dispatcher.allow_parking();
    }

    /// Disables parking mode, returning to deterministic test execution.
    pub fn forbid_parking(&self) {
        self.dispatcher.forbid_parking();
    }

    /// Updates app state.
    pub fn update<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        let mut app = self.app.borrow_mut();
        f(&mut app)
    }

    /// Updates a window and calls draw to render.
    pub fn update_window<R>(
        &mut self,
        window: AnyWindowHandle,
        f: impl FnOnce(AnyView, &mut Window, &mut App) -> R,
    ) -> Result<R> {
        let mut app = self.app.borrow_mut();
        app.update_window(window, f)
    }

    /// Captures a screenshot from a window.
    ///
    /// Requires that the context was created with a renderer factory that
    /// returns `Some` via [`HeadlessAppContext::with_platform`].
    pub fn capture_screenshot(&mut self, window: AnyWindowHandle) -> Result<RgbaImage> {
        let mut app = self.app.borrow_mut();
        app.update_window(window, |_, window, _| window.render_to_image())?
    }

    /// Returns the text system.
    pub fn text_system(&self) -> &Arc<TextSystem> {
        &self.text_system
    }

    /// Returns the background executor.
    pub fn background_executor(&self) -> &BackgroundExecutor {
        &self.background_executor
    }

    /// Returns the foreground executor.
    pub fn foreground_executor(&self) -> &ForegroundExecutor {
        &self.foreground_executor
    }
}

/// Aspen fork: how long each part of a turn of the main thread's loop held it
/// ([`HeadlessAppContext::turn`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Turn {
    /// The tasks that were ready, all of them.
    pub tasks: Duration,
    /// Handling the input.
    pub input: Duration,
    /// Drawing and submitting the frame.
    pub frame: Duration,
}

impl Drop for HeadlessAppContext {
    fn drop(&mut self) {
        // Shut down the app so windows are closed and entity handles are
        // released before the LeakDetector runs.
        self.app.borrow_mut().shutdown();
    }
}

impl AppContext for HeadlessAppContext {
    fn new<T: 'static>(&mut self, build_entity: impl FnOnce(&mut Context<T>) -> T) -> Entity<T> {
        let mut app = self.app.borrow_mut();
        app.new(build_entity)
    }

    fn reserve_entity<T: 'static>(&mut self) -> Reservation<T> {
        let mut app = self.app.borrow_mut();
        app.reserve_entity()
    }

    fn insert_entity<T: 'static>(
        &mut self,
        reservation: Reservation<T>,
        build_entity: impl FnOnce(&mut Context<T>) -> T,
    ) -> Entity<T> {
        let mut app = self.app.borrow_mut();
        app.insert_entity(reservation, build_entity)
    }

    fn update_entity<T: 'static, R>(
        &mut self,
        handle: &Entity<T>,
        update: impl FnOnce(&mut T, &mut Context<T>) -> R,
    ) -> R {
        let mut app = self.app.borrow_mut();
        app.update_entity(handle, update)
    }

    fn as_mut<'a, T>(&'a mut self, _: &Entity<T>) -> GpuiBorrow<'a, T>
    where
        T: 'static,
    {
        panic!("Cannot use as_mut with HeadlessAppContext. Call update() instead.")
    }

    fn read_entity<T, R>(&self, handle: &Entity<T>, read: impl FnOnce(&T, &App) -> R) -> R
    where
        T: 'static,
    {
        let app = self.app.borrow();
        app.read_entity(handle, read)
    }

    fn update_window<T, F>(&mut self, window: AnyWindowHandle, f: F) -> Result<T>
    where
        F: FnOnce(AnyView, &mut Window, &mut App) -> T,
    {
        let mut lock = self.app.borrow_mut();
        lock.update_window(window, f)
    }

    fn with_window<R>(
        &mut self,
        entity_id: EntityId,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> Option<R> {
        let mut lock = self.app.borrow_mut();
        lock.with_window(entity_id, f)
    }

    fn read_window<T, R>(
        &self,
        window: &WindowHandle<T>,
        read: impl FnOnce(Entity<T>, &App) -> R,
    ) -> Result<R>
    where
        T: 'static,
    {
        let app = self.app.borrow();
        app.read_window(window, read)
    }

    fn background_spawn<R>(&self, future: impl Future<Output = R> + Send + 'static) -> Task<R>
    where
        R: Send + 'static,
    {
        self.background_executor.spawn(future)
    }

    fn read_global<G, R>(&self, callback: impl FnOnce(&G, &App) -> R) -> R
    where
        G: Global,
    {
        let app = self.app.borrow();
        app.read_global(callback)
    }
}
