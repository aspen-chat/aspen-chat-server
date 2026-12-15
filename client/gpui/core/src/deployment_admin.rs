//! What the dashboard's federation and identity provider tabs work out before they ask the
//! deployment (`federationLists.ts`, `Federation.tsx`'s gates, `identityProviderDrafts.ts`): the
//! words naming each federation list, the gates as the form holds them and the change saving
//! sends, and a provider's settings as its form edits them, with the request adding one and the
//! merge patch changing one.

use crate::i18n::tr;
use aspen_client_api::{
    FederationOverview, FederationUpdateRequest, Gate, IdentityProvider,
    IdentityProviderCreateRequest, IdentityProviderUpdateRequest,
};
use aspen_wire::federation::FederationList;

/// Whose crossings a list governs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Users,
    Bots,
}

/// Which way a list governs: one direction, or both through the list they share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Going,
    Coming,
    Shared,
}

/// Whether a list lets through or refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Allow,
    Block,
}

/// What a list governs; `None` for a list this build does not know (a later deployment's), which
/// is never guessed at.
pub fn list_parts(list: FederationList) -> Option<(Who, Way, ListKind)> {
    use FederationList as L;
    use ListKind::{Allow, Block};
    use Way::{Coming, Going, Shared};
    use Who::{Bots, Users};
    Some(match list {
        L::UsersEmigrationAllow => (Users, Going, Allow),
        L::UsersEmigrationBlock => (Users, Going, Block),
        L::UsersImmigrationAllow => (Users, Coming, Allow),
        L::UsersImmigrationBlock => (Users, Coming, Block),
        L::UsersSharedAllow => (Users, Shared, Allow),
        L::UsersSharedBlock => (Users, Shared, Block),
        L::BotsEmigrationAllow => (Bots, Going, Allow),
        L::BotsEmigrationBlock => (Bots, Going, Block),
        L::BotsImmigrationAllow => (Bots, Coming, Allow),
        L::BotsImmigrationBlock => (Bots, Coming, Block),
        L::BotsSharedAllow => (Bots, Shared, Allow),
        L::BotsSharedBlock => (Bots, Shared, Block),
        L::Unrecognized(_) => return None,
    })
}

/// A list's name (`listNames`). A list this build does not know (a later deployment's) is named as
/// the deployment names it, as the TypeScript client's `listHint` names it, never guessed at.
pub fn list_name(list: FederationList) -> String {
    use FederationList as L;
    use tr::federation::list_names as n;
    match list {
        L::UsersEmigrationAllow => n::users_emigration_allow(),
        L::UsersEmigrationBlock => n::users_emigration_block(),
        L::UsersImmigrationAllow => n::users_immigration_allow(),
        L::UsersImmigrationBlock => n::users_immigration_block(),
        L::UsersSharedAllow => n::users_shared_allow(),
        L::UsersSharedBlock => n::users_shared_block(),
        L::BotsEmigrationAllow => n::bots_emigration_allow(),
        L::BotsEmigrationBlock => n::bots_emigration_block(),
        L::BotsImmigrationAllow => n::bots_immigration_allow(),
        L::BotsImmigrationBlock => n::bots_immigration_block(),
        L::BotsSharedAllow => n::bots_shared_allow(),
        L::BotsSharedBlock => n::bots_shared_block(),
        L::Unrecognized(name) => name.as_str().to_owned(),
    }
}

/// Whose crossings a list governs, which way, and whether it lets through or refuses, as its
/// hint (`listHint`); `None` for a list this build does not know.
pub fn list_hint(list: FederationList) -> Option<String> {
    let (who, way, kind) = list_parts(list)?;
    let who = match who {
        Who::Users => tr::federation::users(),
        Who::Bots => tr::federation::bots(),
    };
    let way = match way {
        Way::Going => tr::federation::going(),
        Way::Coming => tr::federation::coming(),
        Way::Shared => tr::federation::shared_list(),
    };
    let kind = match kind {
        ListKind::Allow => tr::federation::gate::allow_list(),
        ListKind::Block => tr::federation::gate::block_list(),
    };
    Some(format!("{who} · {way} · {kind}"))
}

/// The gates a deployment may set; `Unknown` is only ever another deployment's.
pub const SETTABLE_GATES: [Gate; 4] = [Gate::Closed, Gate::Open, Gate::AllowList, Gate::BlockList];

/// A gate's name (`gate`).
pub fn gate_name(gate: Gate) -> String {
    match gate {
        Gate::Closed => tr::federation::gate::closed(),
        Gate::Open => tr::federation::gate::open(),
        Gate::AllowList => tr::federation::gate::allow_list(),
        Gate::BlockList => tr::federation::gate::block_list(),
        // A gate a newer deployment names is shown as one this build cannot tell.
        Gate::Unknown | Gate::Unrecognized => tr::federation::gate::unknown(),
    }
}

/// One kind's gates as the form holds them: each way, whether the two share one list, and
/// whether a first arrival needs a registration invite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindGates {
    pub emigration: Gate,
    pub immigration: Gate,
    pub shared_list: bool,
    pub invite_required: bool,
}

/// The gates of users and of bots, as the form holds them (`gatesOf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gates {
    pub users: KindGates,
    pub bots: KindGates,
}

impl Gates {
    pub fn of(overview: &FederationOverview) -> Gates {
        Gates {
            users: KindGates {
                emigration: overview.users.emigration,
                immigration: overview.users.immigration,
                shared_list: overview.users_shared_list,
                invite_required: overview.users_immigration_invite_required,
            },
            bots: KindGates {
                emigration: overview.bots.emigration,
                immigration: overview.bots.immigration,
                shared_list: overview.bots_shared_list,
                invite_required: overview.bots_immigration_invite_required,
            },
        }
    }

    pub fn kind_mut(&mut self, who: Who) -> &mut KindGates {
        match who {
            Who::Users => &mut self.users,
            Who::Bots => &mut self.bots,
        }
    }

    /// What saving sends to make `saved` into `self`: only the gates that differ.
    pub fn change_from(&self, saved: &Gates) -> FederationUpdateRequest {
        let changed = |now: Gate, was: Gate| (now != was).then_some(now);
        let flag = |now: bool, was: bool| (now != was).then_some(now);
        let KindGates {
            emigration: users_emigration,
            immigration: users_immigration,
            shared_list: users_shared_list,
            invite_required: users_invite,
        } = self.users;
        let KindGates {
            emigration: bots_emigration,
            immigration: bots_immigration,
            shared_list: bots_shared_list,
            invite_required: bots_invite,
        } = self.bots;
        FederationUpdateRequest {
            users_emigration: changed(users_emigration, saved.users.emigration),
            users_immigration: changed(users_immigration, saved.users.immigration),
            users_shared_list: flag(users_shared_list, saved.users.shared_list),
            users_immigration_invite_required: flag(users_invite, saved.users.invite_required),
            bots_emigration: changed(bots_emigration, saved.bots.emigration),
            bots_immigration: changed(bots_immigration, saved.bots.immigration),
            bots_shared_list: flag(bots_shared_list, saved.bots.shared_list),
            bots_immigration_invite_required: flag(bots_invite, saved.bots.invite_required),
        }
    }
}

/// The most linked accounts the deployment counts; it answers one more for "more than this".
pub const LINKED_COUNTED: i64 = 1000;

/// A provider's settings as its form edits them (`Draft`); the secret is only ever typed,
/// never read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDraft {
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    /// A secret to send: required to add one, and on an edit only to replace the old.
    pub client_secret: String,
    pub enabled: bool,
    pub skip_invite: bool,
    pub enforces_two_factor: bool,
    pub trust_email: bool,
}

impl ProviderDraft {
    /// As the deployment takes a provider whose request leaves the choices out (`NEW_PROVIDER`).
    pub fn new_provider() -> ProviderDraft {
        ProviderDraft {
            name: String::new(),
            issuer: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            enabled: true,
            skip_invite: false,
            enforces_two_factor: false,
            trust_email: false,
        }
    }

    pub fn of(provider: &IdentityProvider) -> ProviderDraft {
        ProviderDraft {
            name: provider.name.clone(),
            issuer: provider.issuer.clone(),
            client_id: provider.client_id.clone(),
            client_secret: String::new(),
            enabled: provider.enabled,
            skip_invite: provider.skip_invite,
            enforces_two_factor: provider.enforces_two_factor,
            trust_email: provider.trust_email,
        }
    }

    /// What an edit changed, as a merge patch: a field left as it was is left out, and `None`
    /// when nothing changed, so nothing is sent. The issuer and client id are fixed once a
    /// provider is added, so an edit never sends them; the secret is sent only when the form was
    /// asked to replace it and holds one.
    pub fn patch(
        &self,
        saved: &IdentityProvider,
        replace_secret: bool,
    ) -> Option<IdentityProviderUpdateRequest> {
        let was = ProviderDraft::of(saved);
        let flag = |now: bool, was: bool| (now != was).then_some(now);
        let name = self.name.trim();
        let patch = IdentityProviderUpdateRequest {
            name: (name != was.name).then(|| name.to_owned()),
            client_secret: (replace_secret && !self.client_secret.is_empty())
                .then(|| self.client_secret.clone()),
            enabled: flag(self.enabled, was.enabled),
            skip_invite: flag(self.skip_invite, was.skip_invite),
            enforces_two_factor: flag(self.enforces_two_factor, was.enforces_two_factor),
            trust_email: flag(self.trust_email, was.trust_email),
        };
        let IdentityProviderUpdateRequest {
            name,
            client_secret,
            enabled,
            skip_invite,
            enforces_two_factor,
            trust_email,
        } = &patch;
        let changed = name.is_some()
            || client_secret.is_some()
            || enabled.is_some()
            || skip_invite.is_some()
            || enforces_two_factor.is_some()
            || trust_email.is_some();
        changed.then_some(patch)
    }

    /// The request adding a provider (`createRequest`): its texts trimmed, the secret as typed.
    pub fn create_request(&self) -> IdentityProviderCreateRequest {
        IdentityProviderCreateRequest {
            name: self.name.trim().to_owned(),
            issuer: self.issuer.trim().to_owned(),
            client_id: self.client_id.trim().to_owned(),
            client_secret: self.client_secret.clone(),
            enabled: self.enabled,
            skip_invite: self.skip_invite,
            enforces_two_factor: self.enforces_two_factor,
            trust_email: self.trust_email,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> IdentityProvider {
        serde_json::from_value(serde_json::json!({
            "id": "0190f0a0-0000-7000-8000-0000000000aa",
            "name": "Example Corp",
            "issuer": "https://idp.example.org/realms/staff",
            "clientId": "aspen",
            "enabled": true,
            "skipInvite": false,
            "enforcesTwoFactor": false,
            "trustEmail": true,
            "createdAt": "2026-10-01T00:00:00Z",
            "linkedAccounts": 3,
        }))
        .unwrap()
    }

    fn sent(patch: Option<IdentityProviderUpdateRequest>) -> serde_json::Value {
        serde_json::to_value(patch.expect("something changed")).unwrap()
    }

    #[test]
    fn a_patch_sends_nothing_unchanged_nor_the_secret_unasked() {
        let saved = saved();
        let draft = ProviderDraft::of(&saved);
        assert!(draft.patch(&saved, false).is_none());
        let typed = ProviderDraft {
            client_secret: "typed".into(),
            ..draft.clone()
        };
        assert!(typed.patch(&saved, false).is_none());
        // Asked to replace it but left empty, the secret stays as it is.
        assert!(draft.patch(&saved, true).is_none());
    }

    #[test]
    fn a_patch_sends_only_what_changed_trimmed() {
        let saved = saved();
        let draft = ProviderDraft {
            name: "  Example Staff ".into(),
            enabled: false,
            client_secret: "new secret".into(),
            ..ProviderDraft::of(&saved)
        };
        assert_eq!(
            sent(draft.patch(&saved, true)),
            serde_json::json!({
                "name": "Example Staff",
                "enabled": false,
                "clientSecret": "new secret",
            })
        );
    }

    #[test]
    fn a_patch_never_sends_the_issuer_or_client_id() {
        let saved = saved();
        let draft = ProviderDraft {
            issuer: "https://idp.attacker.example".into(),
            client_id: "other".into(),
            ..ProviderDraft::of(&saved)
        };
        assert!(draft.patch(&saved, false).is_none());
    }

    #[test]
    fn a_new_provider_takes_the_deployments_defaults() {
        let draft = ProviderDraft {
            name: " Example ".into(),
            issuer: " https://idp.example.org ".into(),
            client_id: "aspen ".into(),
            client_secret: " secret with spaces ".into(),
            ..ProviderDraft::new_provider()
        };
        assert_eq!(
            serde_json::to_value(draft.create_request()).unwrap(),
            serde_json::json!({
                "name": "Example",
                "issuer": "https://idp.example.org",
                "clientId": "aspen",
                "clientSecret": " secret with spaces ",
                "enabled": true,
                "skipInvite": false,
                "enforcesTwoFactor": false,
                "trustEmail": false,
            })
        );
    }

    #[test]
    fn saving_the_gates_sends_only_those_changed() {
        let gates = KindGates {
            emigration: Gate::Open,
            immigration: Gate::BlockList,
            shared_list: false,
            invite_required: false,
        };
        let saved = Gates {
            users: gates,
            bots: gates,
        };
        assert_eq!(
            serde_json::to_value(saved.change_from(&saved)).unwrap(),
            serde_json::json!({})
        );
        let mut draft = saved;
        draft.kind_mut(Who::Bots).immigration = Gate::Closed;
        draft.kind_mut(Who::Users).shared_list = true;
        assert_eq!(
            serde_json::to_value(draft.change_from(&saved)).unwrap(),
            serde_json::json!({ "botsImmigration": "closed", "usersSharedList": true })
        );
    }

    #[test]
    fn a_list_hint_names_its_subject_direction_and_kind() {
        assert_eq!(
            list_hint(FederationList::UsersEmigrationAllow).unwrap(),
            "Users · Going elsewhere · Allow list"
        );
        assert_eq!(
            list_hint(FederationList::BotsImmigrationBlock).unwrap(),
            "Bots · Coming here · Block list"
        );
        assert_eq!(
            list_hint(FederationList::UsersSharedBlock).unwrap(),
            "Users · One list for both ways · Block list"
        );
    }

    #[test]
    fn a_list_this_build_does_not_know_is_not_guessed_at() {
        let unknown: FederationList =
            serde_json::from_value(serde_json::json!("pluginsImmigrationAllow")).unwrap();
        assert_eq!(list_hint(unknown), None);
        assert_eq!(list_name(unknown), "pluginsImmigrationAllow");
        assert_eq!(
            serde_json::to_value(unknown).unwrap(),
            serde_json::json!("pluginsImmigrationAllow"),
            "written back as it came, to put a deployment on it or take it off"
        );
    }

    #[test]
    fn every_list_has_parts() {
        for list in FederationList::ALL {
            assert!(list_parts(*list).is_some(), "{list:?}");
        }
    }
}
