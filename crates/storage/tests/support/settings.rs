//! The settings of a business, changed as its panel does.

use tempro_core::{
    BusinessSettings, ConfigurationSaved, EmailPreferences, SettingsChange, StorageError,
};

use super::Store;
use super::business::configuration;
use super::team::Staffed;

/// The change that leaves `settings` as they are.
pub fn same(settings: &BusinessSettings) -> SettingsChange {
    SettingsChange {
        name: settings.name.clone(),
        locale: settings.locale.clone(),
        booking_policy: settings.booking_policy,
        customer_policy: settings.customer_policy,
        emails: settings.emails,
    }
}

/// Makes one change of the owner based on the version stored now.
pub async fn change_settings<S: Store>(
    store: &S,
    s: &Staffed,
    change: SettingsChange,
) -> Result<ConfigurationSaved, StorageError> {
    let version = configuration(store, s.tenant).await.version;
    store
        .change_settings(s.tenant, s.owner, version, change)
        .await
}

/// Changes only the emails, and leaves the rest as it was made.
pub async fn choose_emails<S: Store>(store: &S, s: &Staffed, emails: EmailPreferences) {
    let change = SettingsChange {
        emails,
        ..same(&s.business.settings)
    };
    let changed = change_settings(store, s, change).await;
    changed.expect("settings");
}
