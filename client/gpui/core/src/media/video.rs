//! Video links' players (`video.ts`). The server sends a player only for a provider in its
//! `VIDEO_PROVIDERS` (`server/link_preview/src/video.rs`), and the client frames only a player on
//! a host of its own list, [`PLAYER_HOSTS`], so it never frames a host the server did not vouch
//! for even when the server's list changes first. `spec/media_vectors.json` holds this list and
//! the TypeScript client's together.

use url::Url;

/// Player hosts the client will frame.
pub const PLAYER_HOSTS: [&str; 18] = [
    "www.youtube-nocookie.com",
    "player.vimeo.com",
    "geo.dailymotion.com",
    "www.dailymotion.com",
    "streamable.com",
    "fast.wistia.net",
    "embed.ted.com",
    "www.tiktok.com",
    "player.twitch.tv",
    "clips.twitch.tv",
    "player.bilibili.com",
    "player.youku.com",
    "embed.nicovideo.jp",
    "vk.com",
    "rutube.ru",
    "ok.ru",
    "tv.naver.com",
    "www.aparat.com",
];

/// Players that refuse to load unless `parent` names the hostname of the page framing them.
pub const NEEDS_PARENT: [&str; 2] = ["player.twitch.tv", "clips.twitch.tv"];

/// The address to frame for a player the server sent, or `None` when it may not be framed
/// here: not `https`, not on a host of [`PLAYER_HOSTS`], or a player that needs the framing
/// page's `hostname` where there is none (`playerSrc`).
pub fn player_src(src: &str, hostname: &str) -> Option<String> {
    let mut url = Url::parse(src).ok()?;
    let host = url.host_str()?.to_lowercase();
    if url.scheme() != "https" || !PLAYER_HOSTS.contains(&host.as_str()) {
        return None;
    }
    if NEEDS_PARENT.contains(&host.as_str()) {
        if hostname.is_empty() {
            return None;
        }
        // As `URLSearchParams.set`: the first `parent` takes the value where it stands, any
        // later one goes, and with none it is added at the end.
        let mut set = false;
        let mut pairs: Vec<(String, String)> = Vec::new();
        for (name, value) in url.query_pairs() {
            if name == "parent" {
                if !set {
                    pairs.push((name.into_owned(), hostname.to_owned()));
                    set = true;
                }
            } else {
                pairs.push((name.into_owned(), value.into_owned()));
            }
        }
        if !set {
            pairs.push(("parent".to_owned(), hostname.to_owned()));
        }
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    Some(url.into())
}
