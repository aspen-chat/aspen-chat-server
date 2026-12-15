//! The Aspen protocol versions this client speaks, which it checks another deployment speaks too
//! before signing in there (`spec/federation.md`): the TypeScript client's `protocol.ts`, held to
//! it by `spec/protocol_vectors.json`. A deployment's range is `aspen_wire`'s [`Protocol`], whose
//! `common_version` is the server's own.

pub use aspen_wire::federation::Protocol;

/// This client's: the newest version it knows and the oldest it still speaks.
pub fn client_protocol() -> Protocol {
    Protocol {
        version: 1,
        minimum: 1,
        capabilities: Vec::new(),
    }
}

/// Whether this client and a deployment speaking `theirs` share a version.
pub fn compatible(theirs: &Protocol) -> bool {
    client_protocol().common_version(theirs).is_some()
}

/// Whether a deployment has a capability beyond its version's baseline.
pub fn supports(protocol: &Protocol, capability: &str) -> bool {
    protocol.capabilities.iter().any(|held| held == capability)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// `spec/protocol_vectors.json`, which the TypeScript client's `protocolVectors.test.ts` runs
    /// too.
    #[test]
    fn decides_as_the_vectors_say() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../../spec/protocol_vectors.json")).unwrap();
        let client: Protocol = serde_json::from_value(vectors["client"].clone()).unwrap();
        let ours = client_protocol();
        assert_eq!(
            (ours.version, ours.minimum),
            (client.version, client.minimum)
        );
        for case in vectors["commonVersion"].as_array().unwrap() {
            let a: Protocol = serde_json::from_value(case["a"].clone()).unwrap();
            let b: Protocol = serde_json::from_value(case["b"].clone()).unwrap();
            assert_eq!(
                a.common_version(&b),
                case["common"].as_u64().map(|v| v as u32),
                "{case}"
            );
        }
        for case in vectors["supports"].as_array().unwrap() {
            let protocol: Protocol = serde_json::from_value(case["protocol"].clone()).unwrap();
            assert_eq!(
                supports(&protocol, case["capability"].as_str().unwrap()),
                case["supported"].as_bool().unwrap(),
                "{case}"
            );
        }
    }
}
