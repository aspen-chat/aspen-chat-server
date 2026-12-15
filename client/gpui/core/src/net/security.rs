//! The caller's sign-in and security settings, read as every deployment version writes them.

use super::{Client, Error};
use aspen_client_api::{AuthMethods, Call, SecuritySettings, operations};

/// Who every security request names: nobody reads or changes anyone else's.
pub fn me() -> String {
    "@me".to_owned()
}

/// Reads `body` as the security settings, filling in what a deployment older than identity
/// providers leaves out: it has a password, and no linked identities.
fn read_security(_status: u16, body: &[u8]) -> serde_json::Result<SecuritySettings> {
    let mut settings: serde_json::Value = serde_json::from_slice(body)?;
    if let Some(fields) = settings.as_object_mut() {
        fields
            .entry("hasPassword")
            .or_insert(serde_json::Value::Bool(true));
        fields
            .entry("identities")
            .or_insert(serde_json::Value::Array(Vec::new()));
    }
    serde_json::from_value(settings)
}

impl Client {
    /// How the deployment lets people sign in and register (`GET /auth/methods`): its identity
    /// providers, whether it takes passkeys, and whether registering takes an invite.
    pub async fn auth_methods(&self) -> Result<AuthMethods, Error> {
        self.call(operations::auth_methods(&Default::default()))
            .await
    }

    /// The caller's security settings (`GET /users/@me/security`).
    pub async fn security_settings(&self) -> Result<SecuritySettings, Error> {
        let Call {
            method,
            operation,
            path,
            query,
            headers,
            body,
            decode: _,
        } = operations::get_security(&me());
        self.call(Call::new(
            method,
            operation,
            path,
            query,
            headers,
            body,
            read_security,
        ))
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::read_security;

    const NEWER: &str = r#"{
        "hasPassword": false,
        "identities": [{
            "id": "0192e6a0-0000-7000-8000-000000000001",
            "provider": "0192e6a0-0000-7000-8000-000000000002",
            "providerName": "Example",
            "createdAt": "2026-12-01T00:00:00Z",
            "lastUsedAt": null
        }],
        "passkeyUserHandle": "aGFuZGxl",
        "passkeys": [],
        "recoveryCodesRemaining": 0,
        "totp": false,
        "twoFactorEnabled": false,
        "twoFactorRequired": false,
        "verifiedUntil": "2026-12-01T00:05:00Z"
    }"#;

    #[test]
    fn an_older_deployment_has_a_password_and_no_identities() {
        let mut older: serde_json::Value = serde_json::from_str(NEWER).unwrap();
        let fields = older.as_object_mut().unwrap();
        fields.remove("hasPassword");
        fields.remove("identities");
        let settings = read_security(200, older.to_string().as_bytes()).unwrap();
        assert!(settings.has_password);
        assert!(settings.identities.is_empty());
    }

    #[test]
    fn a_newer_deployment_is_read_as_it_says() {
        let settings = read_security(200, NEWER.as_bytes()).unwrap();
        assert!(!settings.has_password);
        assert_eq!(settings.identities[0].provider_name, "Example");
    }
}
