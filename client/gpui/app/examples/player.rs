//! Plays a provider's video in the desktop's browser view headlessly, as a video card would, and
//! saves what it shows: which codecs the helper's Chromium plays; a player going full screen over
//! the window and back, by Escape, by its own button, and by going away, and a plugin's view
//! refused it; then the player, checked to be moving. `cargo build -p aspen-browser && cargo run -p aspen_gpui --example player --
//! <directory> [player address]`, the address by default a YouTube player (with no cookies) of
//! Big Buck Bunny. Needs the internet. The helper is `ASPEN_BROWSER`, or the one cargo built
//! beside this example's directory.

#[path = "support/pages.rs"]
mod pages;
#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is little"
)]
mod support;

use aspen_gpui::embed::{self, BrowserView, Page};
use gpui_kit::test::TestEventExt;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::drive::{linger, save};

const DEFAULT_PLAYER: &str = "https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ?autoplay=1&mute=1";

/// Three stripes, one for each codec a provider may send, green where Chromium plays it in
/// Media Source Extensions (as players stream) and red where it does not: H.264, VP9, and AV1.
const CODECS: &str = "<!doctype html><style>html,body{margin:0;height:100%}body{display:flex}\
div{flex:1}</style><div></div><div></div><div></div><script>
const types = ['video/mp4; codecs=\"avc1.42E01E\"', 'video/webm; codecs=\"vp9\"',
  'video/mp4; codecs=\"av01.0.05M.08\"'];
document.querySelectorAll('div').forEach((stripe, index) => {
  stripe.style.background = MediaSource.isTypeSupported(types[index]) ? 'lime' : 'red';
});
</script>";

/// A page whose press makes it full screen, or leaves it: blue until pressed, green while full
/// screen, yellow once back, and red where it was refused.
const FULL_SCREEN: &str = "<!doctype html><style>html,body{margin:0;height:100%;background:blue}\
</style><script>
const turn = (colour) => {
  document.documentElement.style.background = document.body.style.background = colour;
};
addEventListener('click', () => {
  if (document.fullscreenElement) {
    document.exitFullscreen();
  } else {
    document.documentElement.requestFullscreen().catch(() => turn('red'));
  }
});
document.addEventListener('fullscreenchange', () => {
  turn(document.fullscreenElement ? 'lime' : 'yellow');
});
</script>";

const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];
const YELLOW: [u8; 3] = [255, 255, 0];
const RED: [u8; 3] = [255, 0, 0];
const WHITE: [u8; 3] = [255, 255, 255];

const AT: Pixels = px(20.);
const VIEW: Size<Pixels> = size(px(640.), px(360.));

/// A page in a window, as a card holds it, under the layer the app's root draws.
struct Harness {
    view: Option<Entity<BrowserView>>,
}

impl Render for Harness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(white())
            .p(AT)
            .child(
                div()
                    .w(VIEW.width)
                    .h(VIEW.height)
                    .children(self.view.clone()),
            )
            .children(embed::full_screen_layer(window, cx))
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let player = args.next().unwrap_or_else(|| DEFAULT_PLAYER.to_owned());
    std::fs::create_dir_all(&directory).unwrap();
    pages::use_built_helper();

    let mut cx = support::drive::app();
    let (window, _) = open(&mut cx, player_at(pages::serve(CODECS), "Codecs"));
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .unwrap();
    let pixel = |at: Pixels| (f32::from(at) * scale) as u32;
    let stripes: Vec<Point<u32>> = (0..3)
        .map(|stripe| {
            point(
                pixel(AT + VIEW.width * ((stripe as f32 + 0.5) / 3.)),
                pixel(AT + VIEW.height / 2.),
            )
        })
        .collect();
    let started = Instant::now();
    let played = loop {
        linger(&mut cx, window, Duration::from_millis(100));
        let image = cx.capture_screenshot(window).unwrap();
        let colours: Vec<[u8; 3]> = stripes
            .iter()
            .map(|at| {
                let pixel = image.get_pixel(at.x, at.y).0;
                [pixel[0], pixel[1], pixel[2]]
            })
            .collect();
        if colours
            .iter()
            .all(|colour| *colour == [0, 255, 0] || *colour == [255, 0, 0])
        {
            break colours;
        }
        if started.elapsed() > Duration::from_secs(60) {
            save(&mut cx, window, &directory, "player-codecs");
            panic!("the codecs were never shown: {colours:?}");
        }
    };
    save(&mut cx, window, &directory, "player-codecs");
    for (codec, colour) in ["H.264", "VP9", "AV1"].iter().zip(&played) {
        let plays = *colour == [0, 255, 0];
        println!("{codec}: {}", if plays { "plays" } else { "does not play" });
    }

    full_screen(&mut cx, &directory);

    let (window, _) = open(&mut cx, player_at(player, "Big Buck Bunny"));
    // The player loads, starts on its own (muted, as a press in the card would start it), and
    // moves: the view's middle changes between two looks a second apart.
    let middle = point(pixel(AT + VIEW.width / 2.), pixel(AT + VIEW.height / 2.));
    let started = Instant::now();
    let mut last: Option<Vec<u8>> = None;
    let mut changes = 0;
    while changes < 3 {
        linger(&mut cx, window, Duration::from_secs(1));
        let image = cx.capture_screenshot(window).unwrap();
        let region: Vec<u8> = (0..64)
            .flat_map(|step| {
                let x = middle.x - 128 + step * 4;
                image.get_pixel(x, middle.y).0
            })
            .collect();
        if last.as_ref().is_some_and(|last| *last != region) {
            changes += 1;
        }
        last = Some(region);
        assert!(
            started.elapsed() < Duration::from_secs(90),
            "the player never moved"
        );
    }
    // Far enough in that the picture shows more than the opening sky.
    linger(&mut cx, window, Duration::from_secs(10));
    save(&mut cx, window, &directory, "player-playing");
    println!("the player plays");
}

/// Takes a player full screen and back, each way there is, and checks that a plugin's view is
/// refused.
fn full_screen(cx: &mut HeadlessAppContext, directory: &Path) {
    let page = pages::serve(FULL_SCREEN);
    let (window, harness) = open(cx, player_at(page.clone(), "Full screen"));
    let middle = point(AT + VIEW.width / 2., AT + VIEW.height / 2.);
    let corner = point(px(3.), px(3.));
    shows(
        cx,
        window,
        "the player in its place",
        &[(middle, BLUE), (corner, WHITE)],
        false,
    );

    click(cx, window, middle);
    shows(
        cx,
        window,
        "the player over the window",
        &[(middle, GREEN), (corner, GREEN)],
        true,
    );
    save(cx, window, directory, "player-full-screen");
    cx.update_window(window, |_, window, cx| {
        window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx)
    })
    .unwrap();
    shows(
        cx,
        window,
        "Escape putting it back",
        &[(middle, YELLOW), (corner, WHITE)],
        false,
    );

    click(cx, window, middle);
    shows(
        cx,
        window,
        "the player over it again",
        &[(middle, GREEN), (corner, GREEN)],
        true,
    );
    click(cx, window, middle);
    shows(
        cx,
        window,
        "its own way back",
        &[(middle, YELLOW), (corner, WHITE)],
        false,
    );

    click(cx, window, middle);
    shows(
        cx,
        window,
        "the player over it once more",
        &[(middle, GREEN), (corner, GREEN)],
        true,
    );
    harness.update(cx, |harness, cx| {
        harness.view = None;
        cx.notify();
    });
    shows(
        cx,
        window,
        "the window without the player",
        &[(middle, WHITE), (corner, WHITE)],
        false,
    );

    let plugin = Page::PluginView {
        src: page,
        title: "A plugin's view".to_owned(),
    };
    let (window, _) = open(cx, |cx| {
        cx.new(|cx| BrowserView::new(plugin, None, None, Some(serde_json::json!({})), cx))
    });
    shows(
        cx,
        window,
        "the plugin's view",
        &[(middle, BLUE), (corner, WHITE)],
        false,
    );
    click(cx, window, middle);
    shows(
        cx,
        window,
        "the plugin's view refused",
        &[(middle, RED), (corner, WHITE)],
        false,
    );
}

/// Runs the app until the window has each of `colours` at its point and is full screen or not as
/// `full` says.
fn shows(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    colours: &[(Point<Pixels>, [u8; 3])],
    full: bool,
) {
    let started = Instant::now();
    loop {
        linger(cx, window, Duration::from_millis(50));
        let image = cx.capture_screenshot(window).unwrap();
        let (scale, is_full) = cx
            .update_window(window, |_, window, _| {
                (window.scale_factor(), window.is_fullscreen())
            })
            .unwrap();
        let drawn: Vec<[u8; 3]> = colours
            .iter()
            .map(|(at, _)| {
                let pixel = |at: Pixels| (f32::from(at) * scale) as u32;
                let [red, green, blue, _] = image.get_pixel(pixel(at.x), pixel(at.y)).0;
                [red, green, blue]
            })
            .collect();
        if is_full == full && drawn.iter().eq(colours.iter().map(|(_, colour)| colour)) {
            println!("saw {what}");
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "never saw {what}: {drawn:?}, full screen: {is_full}"
        );
    }
}

fn click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
}

fn player_at(src: String, title: &str) -> impl FnOnce(&mut App) -> Entity<BrowserView> + use<> {
    let title = title.to_owned();
    move |cx| embed::player(src.clone(), title, Some(src), cx)
}

fn open(
    cx: &mut HeadlessAppContext,
    view: impl FnOnce(&mut App) -> Entity<BrowserView>,
) -> (AnyWindowHandle, Entity<Harness>) {
    let mut harness = None;
    let window = cx
        .open_window(size(px(680.), px(400.)), |window, cx| {
            let view = Some(view(cx));
            let root = cx.new(|_| Harness { view });
            harness = Some(root.clone());
            cx.new(|cx| base::Root::new(root, window, cx))
        })
        .unwrap()
        .into();
    (window, harness.unwrap())
}
