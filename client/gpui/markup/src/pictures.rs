//! Which links in a message's text point at pictures (`imageUrls` and `onlyImageLinks` in
//! `images.ts`), found as [`linkify`] finds links.

use crate::js;
use crate::linkify::{TextRun, linkify};

/// The extensions of the pictures a browser draws: a link whose path ends in one is taken for a
/// picture until its preview says what it is.
const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg"];

/// Whether `url`'s path ends in a picture's extension, whatever its query or fragment.
pub fn is_image_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let path = parsed.path();
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        IMAGE_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Every distinct link in `content` that points straight at a picture, in the order written.
pub fn image_urls(content: &str) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    for run in linkify(content) {
        if let TextRun::Link { url, .. } = run
            && is_image_url(&url)
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    urls
}

/// Whether `content` is nothing but links to pictures with white space between them, in which
/// case a message shows the pictures alone. `is_picture` says whether a link resolves to one,
/// by its extension or by a preview that turned out to be a picture.
pub fn only_image_links(content: &str, is_picture: impl Fn(&str) -> bool) -> bool {
    let runs = linkify(js::trim(content));
    let mut links = 0;
    for run in &runs {
        match run {
            TextRun::Link { url, .. } => {
                if !is_picture(url) {
                    return false;
                }
                links += 1;
            }
            TextRun::Text(text) => {
                if !js::trim(text).is_empty() {
                    return false;
                }
            }
        }
    }
    links > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_known_by_its_path_alone() {
        assert!(is_image_url("https://example.org/a/cat.PNG"));
        assert!(is_image_url("https://example.org/cat.jpeg?size=large#top"));
        assert!(!is_image_url("https://example.org/cat.png/page"));
        assert!(!is_image_url("https://example.org/?file=cat.png"));
        assert!(!is_image_url("https://example.org/png"));
        assert!(!is_image_url("not a url.png"));
    }

    #[test]
    fn picture_links_are_found_once_each_in_order() {
        assert_eq!(
            image_urls(
                "see https://a.example/1.gif and https://a.example/x and https://a.example/1.gif, https://a.example/2.webp"
            ),
            ["https://a.example/1.gif", "https://a.example/2.webp"]
        );
    }

    #[test]
    fn only_picture_links_with_space_between() {
        let all = |_: &str| true;
        assert!(only_image_links(
            " https://a.example/1.gif\nhttps://a.example/2.gif ",
            all
        ));
        assert!(!only_image_links("look https://a.example/1.gif", all));
        assert!(!only_image_links("   ", all));
        assert!(!only_image_links(
            "https://a.example/1.gif https://a.example/page",
            |url| url.ends_with(".gif")
        ));
    }
}
