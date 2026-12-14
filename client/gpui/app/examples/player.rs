//! Plays a provider's video in the desktop's browser view headlessly, as a video card would, and
//! saves what it shows: which codecs the helper's Chromium plays, then the player, checked to be
//! moving. `cargo build -p aspen-browser && cargo run -p aspen_gpui --example player --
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

use aspen_gpui::embed::{self, BrowserView};
use gpui_kit::*;
use std::path::PathBuf;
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

const AT: Pixels = px(20.);
const VIEW: Size<Pixels> = size(px(640.), px(360.));

struct Harness {
    view: Entity<BrowserView>,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(white())
            .p(AT)
            .child(div().w(VIEW.width).h(VIEW.height).child(self.view.clone()))
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let player = args.next().unwrap_or_else(|| DEFAULT_PLAYER.to_owned());
    std::fs::create_dir_all(&directory).unwrap();
    pages::use_built_helper();

    let mut cx = support::drive::app();
    let window = open(&mut cx, pages::serve(CODECS), "Codecs");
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

    let window = open(&mut cx, player, "Big Buck Bunny");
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

fn open(cx: &mut HeadlessAppContext, src: String, title: &str) -> AnyWindowHandle {
    cx.open_window(size(px(680.), px(400.)), |window, cx| {
        let view = embed::player(src.clone(), title.to_owned(), Some(src), cx);
        let root = cx.new(|_| Harness { view });
        cx.new(|cx| base::Root::new(root, window, cx))
    })
    .unwrap()
    .into()
}
