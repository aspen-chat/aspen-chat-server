//! What the engine sets in its own answer before applying it.
//!
//! A receiver decodes each section by its own answer for the section's payload type: libwebrtc
//! makes a section's decoders from its local description, and the answer it writes names none of
//! the offer's `stereo=1`, so a share's sound, offered in stereo, would be decoded in mono. The
//! answer says `stereo=1` (RFC 7587 §7.1: the receiver prefers stereo) on the Opus payload type
//! of each section carrying a share's sound, before `setLocalDescription`.
//!
//! A share's sound offered under the payload type the microphones also have is answered as
//! written, since sections bundled on one transport must give a payload type one configuration
//! (RFC 8843 §7.1).
//!
//! `spec/stereo_answer_vectors.json` holds this to the web client's `stereoAnswer`
//! (`client/packages/protocol/src/stereoAnswer.ts`).

use std::io::Cursor;

/// `answer` with `stereo=1` on the Opus payload type of each section `share_sound` names by its
/// `a=mid`, where no other section has that payload type. `Err` where the answer cannot be read.
pub fn stereo_answer(answer: &str, share_sound: &[&str]) -> Result<String, sdp::Error> {
    let mut description = sdp::SessionDescription::unmarshal(&mut Cursor::new(answer.as_bytes()))?;
    let carries_share = |media: &sdp::MediaDescription| {
        media
            .attribute("mid")
            .flatten()
            .is_some_and(|mid| share_sound.contains(&mid))
    };
    let shared_elsewhere: Vec<String> = description
        .media_descriptions
        .iter()
        .filter(|media| !carries_share(media))
        .flat_map(|media| media.media_name.formats.iter().cloned())
        .collect();
    for media in description
        .media_descriptions
        .iter_mut()
        .filter(|media| carries_share(media))
    {
        let opus: Vec<String> = media
            .attributes
            .iter()
            .filter(|a| a.key == "rtpmap")
            .filter_map(|a| a.value.as_deref().and_then(rtpmap))
            .filter(|(_, encoding)| encoding.eq_ignore_ascii_case("opus"))
            .map(|(payload_type, _)| payload_type.to_owned())
            .filter(|payload_type| !shared_elsewhere.contains(payload_type))
            .collect();
        for payload_type in opus {
            set_stereo(&mut media.attributes, &payload_type);
        }
    }
    Ok(description.marshal())
}

/// An `a=rtpmap` value's payload type and encoding name (RFC 8866 §6.6).
fn rtpmap(value: &str) -> Option<(&str, &str)> {
    let (payload_type, encoding) = value.split_once(' ')?;
    Some((payload_type, encoding.split('/').next()?))
}

/// Sets `stereo=1` among `payload_type`'s format parameters: in place of a `stereo` it has, after
/// those it has otherwise, and in an `a=fmtp` of its own after its `a=rtpmap` where it has none.
fn set_stereo(attributes: &mut Vec<sdp::description::common::Attribute>, payload_type: &str) {
    let fmtp = attributes.iter_mut().find(|a| {
        a.key == "fmtp"
            && a.value
                .as_deref()
                .and_then(|v| v.split_once(' '))
                .is_some_and(|(pt, _)| pt == payload_type)
    });
    if let Some(fmtp) = fmtp {
        let value = fmtp.value.as_deref().unwrap_or_default();
        let (_, params) = value.split_once(' ').unwrap_or((value, ""));
        let mut params: Vec<(String, String)> = params
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (name, value) = p.split_once('=').unwrap_or((p, ""));
                (name.trim().to_owned(), value.trim().to_owned())
            })
            .collect();
        match params
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case("stereo"))
        {
            Some((_, value)) => *value = "1".to_owned(),
            None => params.push(("stereo".to_owned(), "1".to_owned())),
        }
        let params: Vec<String> = params
            .into_iter()
            .map(|(name, value)| {
                if value.is_empty() {
                    name
                } else {
                    format!("{name}={value}")
                }
            })
            .collect();
        fmtp.value = Some(format!("{payload_type} {}", params.join(";")));
        return;
    }
    let after = attributes
        .iter()
        .position(|a| {
            a.key == "rtpmap"
                && a.value
                    .as_deref()
                    .and_then(rtpmap)
                    .is_some_and(|(pt, _)| pt == payload_type)
        })
        .map_or(attributes.len(), |at| at + 1);
    attributes.insert(
        after,
        sdp::description::common::Attribute::new(
            "fmtp".to_owned(),
            Some(format!("{payload_type} stereo=1")),
        ),
    );
}
