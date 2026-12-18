//! The caller's preferences ([`PreferenceStore`]): the account's, read with each bootstrap and
//! again when another of their devices writes them, and this install's. A change is told to the
//! views as `Topic::Preference` of each key whose value changed.

use super::Sync;
use super::reads::ANNOUNCED_READ_ATTEMPTS;
use crate::net::Error;
use crate::preferences::{AccountValue, DevicePreference, PreferenceStore, TYPING_NOTICES};
use crate::store::Topic;
use aspen_client_api::operations as ops;
use aspen_client_api::{UserPreferences, UserPreferencesPatch};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::cell::Ref;

impl Sync {
    /// The preferences held. Never hold it across a call into the sync, which may write.
    pub fn preferences(&self) -> Ref<'_, PreferenceStore> {
        self.0.preferences.store.borrow()
    }

    /// Keeps `value` on this install.
    pub fn set_device_preference<T: Serialize>(&self, preference: &DevicePreference<T>, value: &T) {
        let changed = self
            .0
            .preferences
            .store
            .borrow()
            .set_device(preference, value);
        self.tell_preferences(changed.into_iter().collect());
    }

    /// Writes account preferences together, in one request, so no reader on any of the
    /// caller's devices sees some written without the rest. They are held as the deployment
    /// answers once it has; the `userPreferencesChanged` it announces then changes nothing here.
    pub async fn set_account_preferences(&self, values: &[AccountValue]) -> Result<(), Error> {
        let me = String::from("@me");
        let home = self.0.preferences_home.as_ref().unwrap_or(&self.0.client);
        let answer = home
            .call(ops::update_preferences(
                &me,
                &UserPreferencesPatch(PreferenceStore::patch(values)),
            ))
            .await?;
        self.install_account_preferences(answer);
        Ok(())
    }

    pub(super) fn install_account_preferences(&self, read: UserPreferences) {
        let changed = self
            .0
            .preferences
            .store
            .borrow_mut()
            .replace_account(read.values, read.updated_at);
        self.tell_preferences(changed);
    }

    /// Forgets the account's preferences as the store forgets what it holds, unless they are
    /// the home's.
    pub(super) fn clear_account_preferences(&self) {
        if self.0.preferences_home.is_some() {
            return;
        }
        let changed = self.0.preferences.store.borrow_mut().clear_account();
        self.tell_preferences(changed);
    }

    /// Reads the account's preferences again when another device wrote them after those held
    /// were written. The values stay out of the event stream, which everyone receives.
    pub(super) fn preferences_written(&self, written: DateTime<Utc>) {
        if self.0.preferences_home.is_some() || !self.0.preferences.store.borrow().stale_at(written)
        {
            return;
        }
        let generation = self.0.state.borrow().generation;
        let sync = self.clone();
        self.spawn(async move {
            // What a read answers says when it was written, so one older than the write
            // announced is known to have come before its commit, and is made again.
            for _ in 0..ANNOUNCED_READ_ATTEMPTS {
                sync.committed().await;
                if !sync.current(generation) || !sync.0.preferences.store.borrow().stale_at(written)
                {
                    return;
                }
                let me = String::from("@me");
                match sync.0.client.call(ops::get_preferences(&me)).await {
                    Ok(read) if sync.current(generation) => {
                        sync.install_account_preferences(read);
                        if !sync.0.preferences.store.borrow().stale_at(written) {
                            return;
                        }
                    }
                    Ok(_) => return,
                    Err(error) => {
                        log::warn!("reading the account's preferences failed: {error}");
                        if !error.passes() {
                            return;
                        }
                    }
                }
            }
        });
    }

    /// Tells every sync sharing the preferences that `keys` changed, wherever the change was
    /// made: the home's sync, or one of a deployment it signed in to.
    fn tell_preferences(&self, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        let topics: Vec<Topic> = keys.into_iter().map(Topic::Preference).collect();
        for reader in self.0.preferences.readers() {
            reader.preferences_changed(&topics);
        }
    }

    fn preferences_changed(&self, topics: &[Topic]) {
        let typing = Topic::Preference(TYPING_NOTICES.key.to_string());
        if topics.contains(&typing) && !self.preferences().account(&TYPING_NOTICES) {
            self.stop_all_typing();
        }
        let listener = self.0.listener.borrow().clone();
        if let Some(listener) = listener {
            listener.changed(topics);
        }
    }
}
