//! Contacting another deployment: reading its document and checking the key it presents
//! against the one pinned for it.

use crate::aspen_config::FederationConfig;
use crate::context::GlobalServerContext;
use crate::federation::keys::{DeploymentDocument, current_of, follow_handovers};
use crate::federation::{Domain, Listed, Origin, fetch, get, own_domain, standing};
use crate::t;
use aspen_schema::federated_deployment;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::scoped_futures::ScopedFutureExt;
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use serde::Serialize;
use utoipa::ToSchema;

/// What contacting a deployment found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ContactOutcome {
    /// It had no pinned key, and the one it presented is now pinned.
    Pinned,
    /// It presented its pinned key.
    Confirmed,
    /// It replaced its key as planned: handovers lead from the pinned key to the one it
    /// presented, which is now pinned.
    HandedOver,
    /// It presented a different key that nothing vouches for, which is refused and kept as its
    /// offered key until an administrator accepts it.
    KeyChanged,
}

/// Reads `domain`'s document and checks its key against the one pinned, pinning it when none
/// is. A deployment not yet known is recorded as first contacted, so callers decide whether
/// policy admits it before contacting it.
pub async fn contact(
    state: &GlobalServerContext,
    domain: &Domain,
) -> crate::Result<(Listed, ContactOutcome)> {
    let document =
        fetch_document(&state.config.federation, &state.federation_client, domain).await?;
    // The connection is taken once the other deployment has answered, not held while it might.
    record_contact(
        state.connection_pool.get().await?.as_mut(),
        domain,
        &document,
    )
    .await
}

/// Contacts `domain` on the strength of a statement said to be signed by it: its document is
/// read, and `verify` checks the statement against the key the document presents before anything
/// is recorded, so a statement that does not verify records and pins nothing, and a stranger's
/// name in a forged statement leaves no row behind. The key [`record_contact`] then pins, or
/// keeps, is the one presented whenever it does not refuse it (`KeyChanged`), so the statement
/// verified against the key that stands.
pub async fn contact_verifying<T>(
    state: &GlobalServerContext,
    domain: &Domain,
    verify: impl FnOnce(&[u8]) -> crate::Result<T>,
) -> crate::Result<(Listed, ContactOutcome, T)> {
    let document =
        fetch_document(&state.config.federation, &state.federation_client, domain).await?;
    let presented = current_of(&document).ok_or_else(|| {
        crate::Error::DeploymentUnreachable(t!(
            "federationDocumentInvalid",
            domain = domain.as_str()
        ))
    })?;
    let verified = verify(&presented)?;
    let (listed, outcome) = record_contact(
        state.connection_pool.get().await?.as_mut(),
        domain,
        &document,
    )
    .await?;
    Ok((listed, outcome, verified))
}

/// `domain`'s document as it is now, which must name `domain` and present a key this
/// deployment can use (`keys::current_of`).
pub async fn fetch_document(
    config: &FederationConfig,
    client: &reqwest::Client,
    domain: &Domain,
) -> crate::Result<DeploymentDocument> {
    if own_domain(config).as_ref() == Some(domain) {
        return Err(crate::Error::Validation(t!("federationOwnDomain")));
    }
    let document = fetch::document(client, domain).await?;
    check_document(domain, &document)?;
    Ok(document)
}

/// Whether a document fetched for `domain` is one: it names `domain`, and its current key is
/// one this deployment can use: ML-DSA-65 and Ed25519 together, whole.
fn check_document(domain: &Domain, document: &DeploymentDocument) -> crate::Result<()> {
    if document.domain != *domain {
        return Err(crate::Error::DeploymentUnreachable(t!(
            "federationDocumentOtherDomain",
            domain = document.domain.as_str()
        )));
    }
    if current_of(document).is_none() {
        return Err(crate::Error::DeploymentUnreachable(t!(
            "federationDocumentInvalid",
            domain = domain.as_str()
        )));
    }
    Ok(())
}

/// Checks the key `document` presents against the one pinned for `domain`, as [`contact`]
/// describes. A key nothing vouches for suspends the deployment until an administrator accepts
/// it, since the key pinned may be in someone else's hands: everything it signs is refused
/// (`received::receive`), and its users signed in here are signed out by a job saved with it.
pub async fn record_contact(
    conn: &mut AsyncPgConnection,
    domain: &Domain,
    document: &DeploymentDocument,
) -> crate::Result<(Listed, ContactOutcome)> {
    let presented = current_of(document).ok_or_else(|| {
        crate::Error::DeploymentUnreachable(t!(
            "federationDocumentInvalid",
            domain = domain.as_str()
        ))
    })?;
    let recorded = record_key(conn, domain, document, presented).await?;
    if recorded.1 == ContactOutcome::KeyChanged {
        standing::shut_out(conn, Some(domain.clone())).await?;
    }
    Ok(recorded)
}

async fn record_key(
    conn: &mut AsyncPgConnection,
    domain: &Domain,
    document: &DeploymentDocument,
    presented: Vec<u8>,
) -> crate::Result<(Listed, ContactOutcome)> {
    let domain = domain.clone();
    conn.transaction(|conn| {
        async move {
            diesel::insert_into(federated_deployment::table)
                .values((
                    federated_deployment::domain.eq(&domain),
                    federated_deployment::origin.eq(Origin::FirstContact),
                ))
                .on_conflict_do_nothing()
                .execute(conn)
                .await?;
            let (pinned, offered): (Option<Vec<u8>>, Option<Vec<u8>>) = federated_deployment::table
                .find(&domain)
                .select((
                    federated_deployment::public_key,
                    federated_deployment::offered_key,
                ))
                .for_update()
                .first(conn)
                .await?;
            let row = federated_deployment::table.find(&domain);
            let now = diesel::dsl::now;
            // What it says of itself is recorded whatever its key: it is only read, never
            // trusted with anything.
            let software = document.software.clone();
            diesel::update(row)
                .set((
                    federated_deployment::protocol_version
                        .eq(i32::try_from(document.protocol.version).unwrap_or(i32::MAX)),
                    federated_deployment::protocol_minimum
                        .eq(i32::try_from(document.protocol.minimum).unwrap_or(i32::MAX)),
                    federated_deployment::capabilities.eq(document
                        .protocol
                        .capabilities
                        .iter()
                        .map(|c| Some(c.clone()))
                        .collect::<Vec<_>>()),
                    federated_deployment::software_name
                        .eq(software.as_ref().map(|s| s.name.clone())),
                    federated_deployment::software_version
                        .eq(software.as_ref().map(|s| s.version.clone())),
                ))
                .execute(conn)
                .await?;
            let outcome = match pinned {
                None => {
                    diesel::update(row)
                        .set((
                            federated_deployment::public_key.eq(&presented),
                            federated_deployment::first_contact_at.eq(now),
                            federated_deployment::last_contact_at.eq(now),
                        ))
                        .execute(conn)
                        .await?;
                    ContactOutcome::Pinned
                }
                Some(pinned)
                    if pinned == presented
                        || follow_handovers(document, &pinned).as_ref() == Some(&presented) =>
                {
                    diesel::update(row)
                        .set((
                            federated_deployment::public_key.eq(&presented),
                            federated_deployment::last_contact_at.eq(now),
                            federated_deployment::offered_key.eq(None::<Vec<u8>>),
                            federated_deployment::offered_key_at.eq(None::<DateTime<Utc>>),
                        ))
                        .execute(conn)
                        .await?;
                    if pinned == presented {
                        ContactOutcome::Confirmed
                    } else {
                        tracing::info!(%domain, "a deployment handed over to a new key");
                        ContactOutcome::HandedOver
                    }
                }
                Some(_) => {
                    // The time a key was first offered is kept while the same key is.
                    if offered.as_deref() != Some(presented.as_slice()) {
                        diesel::update(row)
                            .set((
                                federated_deployment::offered_key.eq(&presented),
                                federated_deployment::offered_key_at.eq(now),
                            ))
                            .execute(conn)
                            .await?;
                    }
                    tracing::warn!(
                        %domain,
                        "a deployment presented a key other than the one pinned, with no handover"
                    );
                    ContactOutcome::KeyChanged
                }
            };
            Ok::<_, crate::Error>((get(conn, &domain).await?, outcome))
        }
        .scope_boxed()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FederationKeyId;
    use crate::federation::keys::{DocumentKey, Gates, KeyAlgorithm};
    use crate::federation::{Gate, composite};
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    #[test]
    fn a_document_must_name_its_own_domain_and_a_whole_composite_key() {
        let domain = Domain::parse("b.example").unwrap();
        let document = |named: &str, key: &str| DeploymentDocument {
            domain: Domain::parse(named).unwrap(),
            keys: vec![DocumentKey {
                id: FederationKeyId::new(),
                algorithm: KeyAlgorithm::MlDsa65Ed25519,
                public_key: key.to_string(),
                created_at: Utc::now(),
                retired_at: None,
                handover: None,
            }],
            users: Gates {
                emigration: Gate::Open,
                immigration: Gate::Open,
            },
            bots: Gates {
                emigration: Gate::Closed,
                immigration: Gate::Closed,
            },
            protocol: Default::default(),
            software: None,
        };
        let key = URL_SAFE_NO_PAD.encode([7u8; composite::PUBLIC_KEY_LEN]);
        assert!(check_document(&domain, &document("b.example", &key)).is_ok());
        assert!(check_document(&domain, &document("c.example", &key)).is_err());
        let short = URL_SAFE_NO_PAD.encode([7u8; composite::PUBLIC_KEY_LEN - 1]);
        assert!(check_document(&domain, &document("b.example", &short)).is_err());
        let ed25519_alone = URL_SAFE_NO_PAD.encode([7u8; 32]);
        assert!(check_document(&domain, &document("b.example", &ed25519_alone)).is_err());
    }
}
