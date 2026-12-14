use super::text::{TextHead, head_lines, text_language};
use super::video::{NEEDS_PARENT, PLAYER_HOSTS, player_src};
use super::*;
use crate::safe_url::{mailto_url, media_url, message_link_url, web_page_url};
use aspen_wire::attachment::AttachmentPreview;
use aspen_wire::message_enum::Attachment;
use serde_json::Value;

/// The vectors `spec/media_vectors.json` holds this client and the TypeScript client to.
fn spec() -> Value {
    serde_json::from_str(include_str!("../../../../../spec/media_vectors.json")).unwrap()
}

fn strings(value: &Value) -> Vec<String> {
    serde_json::from_value(value.clone()).unwrap()
}

fn text_of(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

#[test]
fn the_lists_are_the_typescript_clients() {
    let spec = spec();
    let files = &spec["textFiles"];
    assert_eq!(strings(&files["types"]), text::TEXT_TYPES);
    assert_eq!(strings(&files["extensions"]), text::TEXT_EXTENSIONS);
    assert_eq!(strings(&files["plainExtensions"]), text::PLAIN_EXTENSIONS);
    let named: std::collections::BTreeMap<String, String> =
        serde_json::from_value(files["namedFiles"].clone()).unwrap();
    let ours: std::collections::BTreeMap<String, String> = text::NAMED_FILES
        .iter()
        .map(|(name, language)| ((*name).to_owned(), (*language).to_owned()))
        .collect();
    assert_eq!(named, ours);
    assert_eq!(strings(&spec["playerHosts"]), PLAYER_HOSTS);
    assert_eq!(strings(&spec["needsParent"]), NEEDS_PARENT);
}

#[test]
fn file_names_show_plainly() {
    for vector in spec()["plainFileName"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        assert_eq!(plain_file_name(name), vector["shown"], "{name:?}");
    }
}

#[test]
fn text_files_read_as_the_typescript_client_reads_them() {
    for vector in spec()["textLanguage"].as_array().unwrap() {
        let (name, mime) = (
            vector["fileName"].as_str().unwrap(),
            vector["mimeType"].as_str().unwrap(),
        );
        let expected = match &vector["language"] {
            Value::Bool(false) => None,
            language => Some(text_of(language)),
        };
        assert_eq!(text_language(name, mime), expected, "{name} {mime}");
    }
    for vector in spec()["headLines"].as_array().unwrap() {
        let head = head_lines(
            vector["text"].as_str().unwrap(),
            vector["complete"].as_bool().unwrap(),
            vector["maxLines"].as_u64().unwrap() as usize,
        );
        let expected = TextHead {
            text: vector["head"]["text"].as_str().unwrap().to_owned(),
            more: vector["head"]["more"].as_bool().unwrap(),
        };
        assert_eq!(head, expected, "{vector}");
    }
}

#[test]
fn addresses_are_checked_as_the_typescript_client_checks_them() {
    let spec = spec();
    for vector in spec["safeUrls"].as_array().unwrap() {
        let url = vector["url"].as_str().unwrap();
        assert_eq!(web_page_url(url), text_of(&vector["webPage"]), "{url}");
        assert_eq!(
            message_link_url(url),
            text_of(&vector["messageLink"]),
            "{url}"
        );
        assert_eq!(media_url(url, false), text_of(&vector["media"]), "{url}");
        assert_eq!(
            media_url(url, true),
            text_of(&vector["mediaLoopback"]),
            "{url}"
        );
    }
    for vector in spec["mailto"].as_array().unwrap() {
        assert_eq!(
            mailto_url(vector["address"].as_str().unwrap()),
            vector["url"]
        );
    }
    for vector in spec["playerSrc"].as_array().unwrap() {
        let (src, hostname) = (
            vector["src"].as_str().unwrap(),
            vector["hostname"].as_str().unwrap(),
        );
        assert_eq!(
            player_src(src, hostname),
            text_of(&vector["player"]),
            "{src}"
        );
    }
}

#[test]
fn link_previews_sort_as_the_typescript_client_sorts_them() {
    for vector in spec()["linkPictures"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let previews: Vec<LinkPreview> =
            serde_json::from_value(vector["previews"].clone()).unwrap();
        let sorted = link_pictures(vector["content"].as_str().unwrap(), &previews, false);
        let pictures: Vec<Value> = sorted
            .pictures
            .iter()
            .map(|picture| {
                serde_json::json!({
                    "src": picture.src, "name": picture.name,
                    "width": picture.width, "height": picture.height,
                })
            })
            .collect();
        assert_eq!(Value::from(pictures), vector["pictures"], "{name}");
        let cards: Vec<Value> = sorted
            .cards
            .iter()
            .map(|(card, spoilered)| {
                serde_json::json!({
                    "url": card.url, "imageUrl": card.image_url, "spoilered": spoilered,
                })
            })
            .collect();
        assert_eq!(Value::from(cards), vector["cards"], "{name}");
        assert_eq!(sorted.picture_only, vector["pictureOnly"], "{name}");
    }
}

fn attachment(name: &str, mime_type: &str) -> Attachment {
    Attachment {
        id: AttachmentId(uuid::Uuid::now_v7()),
        file_name: name.into(),
        mime_type: mime_type.into(),
        download_url: format!("https://media.example.org/{name}"),
        width: None,
        height: None,
        description: None,
        preview: None,
        inline: true,
        spoiler: false,
    }
}

fn preview(name: &str, width: u32, height: u32) -> Option<AttachmentPreview> {
    Some(AttachmentPreview {
        url: format!("https://media.example.org/preview/{name}"),
        mime_type: "image/webp".into(),
        width,
        height,
    })
}

#[test]
fn attachments_sort_by_what_they_are_and_how_they_are_served() {
    let photo = Attachment {
        width: Some(4000),
        height: Some(3000),
        preview: preview("photo.webp", 1280, 960),
        ..attachment("photo.jpg", "image/jpeg")
    };
    let svg = Attachment {
        inline: false,
        ..attachment("drawing.svg", "image/svg+xml")
    };
    let drawn = Attachment {
        inline: false,
        preview: preview("drawn.webp", 300, 200),
        ..attachment("drawn.svg", "image/svg+xml")
    };
    let heic = Attachment {
        inline: false,
        ..attachment("phone.heic", "image/heic")
    };
    let poster = Attachment {
        preview: preview("clip.webp", 640, 360),
        ..attachment("clip.mp4", "video/mp4")
    };
    let unposted = attachment("raw.mov", "video/quicktime");
    let sound = attachment("song.ogg", "audio/ogg");
    let code = attachment("main.rs", "application/octet-stream");
    let zip = attachment("all.zip", "application/zip");
    let elsewhere = Attachment {
        download_url: "javascript:alert(1)".into(),
        ..attachment("bad.png", "image/png")
    };
    let missing = AttachmentId(uuid::Uuid::now_v7());
    let coming = AttachmentId(uuid::Uuid::now_v7());
    let held: Vec<(AttachmentId, Held)> = [
        &photo, &svg, &drawn, &heic, &poster, &unposted, &sound, &code, &zip, &elsewhere,
    ]
    .into_iter()
    .map(|record| (record.id, Held::Record(record)))
    .chain([(missing, Held::Missing), (coming, Held::Coming)])
    .collect();
    let sorted = sort(&held, Vec::new(), false);
    let ids = |shown: &[Shown]| shown.iter().map(|shown| shown.id).collect::<Vec<_>>();
    let pictures: Vec<AttachmentId> = sorted
        .pictures
        .iter()
        .filter_map(|picture| picture.attachment)
        .collect();
    assert_eq!(pictures, [photo.id, drawn.id]);
    // A photo keeps its own size and shows its preview inline; a drawing served to be saved is
    // its preview alone, at the preview's size.
    assert_eq!(sorted.pictures[0].width, Some(4000));
    assert_eq!(sorted.pictures[0].shown(), photo.download_url);
    assert_eq!(sorted.pictures[1].width, Some(300));
    assert_eq!(
        sorted.pictures[1].shown(),
        "https://media.example.org/preview/drawn.webp"
    );
    assert_eq!(sorted.pictures[1].src, drawn.download_url);
    assert_eq!(ids(&sorted.videos), [poster.id]);
    assert_eq!(ids(&sorted.sounds), [sound.id]);
    assert_eq!(ids(&sorted.files), [heic.id, unposted.id, zip.id]);
    let texts: Vec<_> = sorted
        .texts
        .iter()
        .map(|text| (text.file.id, text.language.clone()))
        .collect();
    assert_eq!(
        texts,
        [
            (svg.id, Some("svg".to_owned())),
            (code.id, Some("rs".to_owned()))
        ]
    );
    assert_eq!(sorted.unavailable, [elsewhere.id, missing]);
    assert_eq!(sorted.coming, [coming]);
}

#[test]
fn a_shown_file_is_named_plainly_and_described_only_when_it_says_something() {
    let named = Attachment {
        description: Some("  ".into()),
        ..attachment("\u{202E}gnp.exe", "application/octet-stream")
    };
    let described = Attachment {
        description: Some("a cat asleep".into()),
        ..attachment("cat.png", "image/png")
    };
    let held = [
        (named.id, Held::Record(&named)),
        (described.id, Held::Record(&described)),
    ];
    let sorted = sort(&held, Vec::new(), false);
    assert_eq!(sorted.files[0].file_name, "gnp.exe");
    assert_eq!(sorted.files[0].description, None);
    assert_eq!(
        sorted.pictures[0].alt(|name| format!("Image: {name}")),
        "a cat asleep"
    );
}

#[test]
fn three_pictures_show_and_the_rest_are_counted() {
    let pictures: Vec<Picture> = (0..5)
        .map(|n| Picture {
            src: format!("https://media.example.org/{n}"),
            name: n.to_string(),
            attachment: None,
            width: None,
            height: None,
            description: None,
            preview: None,
            shown: None,
            spoiler: false,
        })
        .collect();
    let (shown, hidden) = split_inline(&pictures);
    assert_eq!((shown.len(), hidden), (3, 2));
    let (shown, hidden) = split_inline(&pictures[..3]);
    assert_eq!((shown.len(), hidden), (3, 0));
}

#[test]
fn room_is_kept_at_the_pictures_proportions() {
    // Small enough to show whole.
    assert_eq!(kept_room(200, 100, 600.), (200., 100.));
    // Too tall: held to the tallest a picture is drawn.
    assert_eq!(kept_room(1000, 2000, 600.), (160., 320.));
    // Too wide for its column.
    assert_eq!(kept_room(1200, 300, 600.), (600., 150.));
}

#[test]
fn a_picture_attachments_address_follows_how_it_is_served() {
    let photo = Attachment {
        preview: preview("photo.webp", 10, 10),
        ..attachment("photo.jpg", "image/jpeg")
    };
    assert_eq!(
        picture_src(&photo, true, false).as_deref(),
        Some("https://media.example.org/preview/photo.webp")
    );
    assert_eq!(
        picture_src(&photo, false, false).as_deref(),
        Some("https://media.example.org/photo.jpg")
    );
    let svg = Attachment {
        inline: false,
        ..attachment("drawing.svg", "image/svg+xml")
    };
    assert_eq!(picture_src(&svg, false, false), None);
    assert_eq!(
        picture_src(&attachment("a.txt", "text/plain"), true, false),
        None
    );
}
