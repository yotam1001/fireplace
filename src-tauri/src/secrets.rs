//! Secrets (the Google refresh token and the OAuth client secret) are kept in Windows
//! Credential Manager through the `keyring` crate. They are never written to the
//! settings or library JSON files.

use fireplace_core::oauth::SecretStore;
use fireplace_core::{Error, Result};
use keyring::Entry;

const SERVICE: &str = "Fireplace";

/// Credential Manager entries are per Windows user, not per data folder. Each store
/// therefore carries the service name its entries live under, so a copy of the app
/// pointed at another data folder cannot read, replace or delete the real one's sign-in.
pub struct CredentialManagerStore {
    service: String,
}

impl CredentialManagerStore {
    /// The store for the app's normal data folder.
    pub fn standard() -> Self {
        CredentialManagerStore { service: SERVICE.to_string() }
    }

    /// A separate set of entries for a data folder chosen with `FIREPLACE_DATA_DIR`.
    /// The same folder always maps to the same entries.
    pub fn for_data_dir(data_dir: &str) -> Self {
        let key = fireplace_core::paths::compare_key(data_dir);
        let digest = fireplace_core::archive::hash_text(&key);
        CredentialManagerStore { service: format!("{SERVICE} ({})", &digest[..12]) }
    }

    fn entry(&self, name: &str) -> Result<Entry> {
        Entry::new(&self.service, name).map_err(|e| Error::Other(format!("Windows Credential Manager is unavailable: {e}")))
    }
}

impl SecretStore for CredentialManagerStore {
    fn get(&self, name: &str) -> Result<Option<String>> {
        match self.entry(name)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(Error::Other(format!("Could not read from Windows Credential Manager: {e}"))),
        }
    }

    fn set(&self, name: &str, value: &str) -> Result<()> {
        self.entry(name)?
            .set_password(value)
            .map_err(|e| Error::Other(format!("Could not save to Windows Credential Manager: {e}")))
    }

    fn delete(&self, name: &str) -> Result<()> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(Error::Other(format!("Could not remove from Windows Credential Manager: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round trip through the real Windows Credential Manager, under a throwaway name
    /// that is removed again at the end.
    #[test]
    fn credential_manager_round_trip() {
        let store = CredentialManagerStore::standard();
        let name = format!("selftest-{}", fireplace_core::fsutil::random_hex(6));
        assert_eq!(store.get(&name).unwrap(), None);
        store.set(&name, "1//0abc-refresh-token-value").unwrap();
        assert_eq!(store.get(&name).unwrap().as_deref(), Some("1//0abc-refresh-token-value"));
        store.set(&name, "replaced").unwrap();
        assert_eq!(store.get(&name).unwrap().as_deref(), Some("replaced"));
        store.delete(&name).unwrap();
        assert_eq!(store.get(&name).unwrap(), None);
        store.delete(&name).unwrap(); // deleting a missing entry is not an error
    }

    #[test]
    fn a_data_dir_override_gets_its_own_entries() {
        let real = CredentialManagerStore::standard();
        let a = CredentialManagerStore::for_data_dir("C:/Temp/fireplace-try-a");
        let a_again = CredentialManagerStore::for_data_dir("c:/temp/Fireplace-Try-A/");
        let b = CredentialManagerStore::for_data_dir("C:/Temp/fireplace-try-b");
        assert_eq!(a.service, a_again.service, "the same folder, however it is spelled");
        assert!(a.service != b.service && a.service != real.service && b.service != real.service);

        let name = format!("selftest-{}", fireplace_core::fsutil::random_hex(6));
        real.set(&name, "the real app's token").unwrap();
        assert_eq!(a.get(&name).unwrap(), None, "the override cannot read the real app's secret");
        a.set(&name, "a trial token").unwrap();
        assert_eq!(a_again.get(&name).unwrap().as_deref(), Some("a trial token"));
        assert_eq!(b.get(&name).unwrap(), None);
        a.delete(&name).unwrap();
        assert_eq!(real.get(&name).unwrap().as_deref(), Some("the real app's token"), "nor replace or delete it");
        real.delete(&name).unwrap();
    }
}
