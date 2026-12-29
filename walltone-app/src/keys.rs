//! API keys and the login for Steam, kept in the system's password store. The Electron app used the
//! `keytar` package for this, and both can read what the other has saved.

const SERVICE: &str = "walltone";

pub fn get(name: &str) -> Result<Option<String>, String> {
    let secret = backend::get(name)?;
    Ok(secret.and_then(|bytes| String::from_utf8(bytes).ok()).filter(|key| !key.is_empty()))
}

/// An empty key removes it.
pub fn set(name: &str, value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() {
        backend::delete(name)
    } else {
        backend::set(name, value.as_bytes())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod backend {
    use super::SERVICE;
    use secret_service::blocking::SecretService;
    use secret_service::EncryptionType;
    use std::collections::HashMap;

    fn connect() -> Result<SecretService<'static>, String> {
        SecretService::connect(EncryptionType::Dh).map_err(|e| {
            format!("There is no password store, such as GNOME Keyring or KeePassXC: {e}")
        })
    }

    fn failed(error: secret_service::Error) -> String {
        format!("The password store refused: {error}")
    }

    fn attributes(name: &str) -> HashMap<&str, &str> {
        HashMap::from([("service", SERVICE), ("account", name)])
    }

    pub fn get(name: &str) -> Result<Option<Vec<u8>>, String> {
        let service = connect()?;
        let found = service.search_items(attributes(name)).map_err(failed)?;
        let Some(item) = found.unlocked.first().or(found.locked.first()) else { return Ok(None) };
        item.ensure_unlocked().or_else(|_| item.unlock()).map_err(failed)?;
        item.get_secret().map(Some).map_err(failed)
    }

    pub fn set(name: &str, value: &[u8]) -> Result<(), String> {
        let service = connect()?;
        let collection = service.get_default_collection().map_err(failed)?;
        collection.ensure_unlocked().or_else(|_| collection.unlock()).map_err(failed)?;
        let mut attributes = attributes(name);
        // libsecret, which keytar uses, only finds items with its own mark.
        attributes.insert("xdg:schema", "org.freedesktop.Secret.Generic");
        let label = format!("{SERVICE}/{name}");
        collection.create_item(&label, attributes, value, true, "text/plain").map_err(failed)?;
        Ok(())
    }

    pub fn delete(name: &str) -> Result<(), String> {
        let service = connect()?;
        let found = service.search_items(attributes(name)).map_err(failed)?;
        for item in found.unlocked.iter().chain(&found.locked) {
            item.ensure_unlocked().or_else(|_| item.unlock()).map_err(failed)?;
            item.delete().map_err(failed)?;
        }
        Ok(())
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod backend {
    use super::SERVICE;
    use keyring::{Entry, Error};

    fn entry(name: &str) -> Result<Entry, String> {
        #[cfg(windows)]
        let entry = Entry::new_with_target(&format!("{SERVICE}/{name}"), SERVICE, name);
        #[cfg(not(windows))]
        let entry = Entry::new(SERVICE, name);
        entry.map_err(failed)
    }

    fn failed(error: Error) -> String {
        format!("The password store refused: {error}")
    }

    pub fn get(name: &str) -> Result<Option<Vec<u8>>, String> {
        match entry(name)?.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    pub fn set(name: &str, value: &[u8]) -> Result<(), String> {
        entry(name)?.set_secret(value).map_err(failed)
    }

    pub fn delete(name: &str) -> Result<(), String> {
        match entry(name)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }
}
