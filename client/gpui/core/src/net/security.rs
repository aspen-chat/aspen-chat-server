//! The caller's sign-in and security settings, read as every deployment version writes them.

use super::{Client, Error};
use aspen_client_api::{
    AuthMethods, LinkedIdentity, OfferedIdentityProvider, SecuritySettings, operations,
};

/// Who every security request names: nobody reads or changes anyone else's.
pub fn me() -> String {
    "@me".to_owned()
}

/// Whether the account has a password; one on a deployment that predates accounts without one
/// does (`hasPassword` in the TypeScript client's `security/api.ts`).
pub fn has_password(settings: &SecuritySettings) -> bool {
    settings.has_password.unwrap_or(true)
}

/// The identity providers linked to the account; none on a deployment that predates them.
pub fn linked_identities(settings: &SecuritySettings) -> &[LinkedIdentity] {
    settings.identities.as_deref().unwrap_or_default()
}

/// The identity providers `GET /auth/methods` offers, in its order; none from a deployment that
/// predates them (`offeredProviders`).
pub fn offered_providers(methods: &AuthMethods) -> &[OfferedIdentityProvider] {
    methods.identity_providers.as_deref().unwrap_or_default()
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
        self.call(operations::get_security(&me())).await
    }
}

#[cfg(test)]
mod tests {
    use super::{has_password, linked_identities};
    use aspen_client_api::SecuritySettings;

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
        let settings: SecuritySettings = serde_json::from_value(older).unwrap();
        assert!(has_password(&settings));
        assert!(linked_identities(&settings).is_empty());
    }

    #[test]
    fn a_newer_deployment_is_read_as_it_says() {
        let settings: SecuritySettings = serde_json::from_str(NEWER).unwrap();
        assert!(!has_password(&settings));
        assert_eq!(linked_identities(&settings)[0].provider_name, "Example");
    }
}
