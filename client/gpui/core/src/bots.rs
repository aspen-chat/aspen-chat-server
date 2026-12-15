//! Bots' logic that does not touch the network (`BotsDialog.tsx`): what making one asks.

use aspen_client_api::BotCreateRequest;

/// The request making a bot named `name`, composed (NFC) as the deployment requires a new name
/// to be, and shown as `display_name` when one is given; `None` while either is blank where it
/// may not be, or longer than the request may carry.
pub fn create_request(name: &str, display_name: &str) -> Option<BotCreateRequest> {
    let name: String = icu_normalizer::ComposingNormalizerBorrowed::new_nfc()
        .normalize(name.trim())
        .into_owned();
    if name.is_empty() {
        return None;
    }
    let display_name = display_name.trim();
    Some(BotCreateRequest {
        name: name.try_into().ok()?,
        display_name: if display_name.is_empty() {
            None
        } else {
            Some(display_name.to_owned().try_into().ok()?)
        },
    })
}

#[cfg(test)]
mod tests {
    use super::create_request;

    #[test]
    fn a_bots_name_is_composed_and_a_blank_display_name_left_out() {
        let request = create_request(" cafe\u{301}_bot ", "  ").unwrap();
        assert_eq!(request.name.as_str(), "caf\u{e9}_bot");
        assert!(request.display_name.is_none());
        let request = create_request("helper", " Helper ").unwrap();
        assert_eq!(
            request.display_name.as_ref().map(|name| name.as_str()),
            Some("Helper")
        );
        assert!(create_request("   ", "Helper").is_none());
        assert!(create_request(&"a".repeat(4096), "").is_none());
    }
}
