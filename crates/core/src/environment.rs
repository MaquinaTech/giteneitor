use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

/// A process environment. Names compare as the system does: ignoring case on Windows, where `PATH` is usually
/// spelled `Path`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Environment(BTreeMap<String, OsString>);

impl Environment {
    pub fn new() -> Self {
        Self::default()
    }

    /// This process's environment. Names that are not valid Unicode, and Windows' hidden `=C:` entries, are left out.
    pub fn current() -> Self {
        std::env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
            .filter(|(name, _)| !name.starts_with('='))
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<&OsStr> {
        if let Some(value) = self.0.get(name) {
            return Some(value);
        }
        if !cfg!(windows) {
            return None;
        }
        self.0.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_os_str())
    }

    /// The value, when it is valid Unicode.
    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name)?.to_str()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn set(&mut self, name: &str, value: impl Into<OsString>) {
        self.remove(name);
        self.0.insert(name.to_owned(), value.into());
    }

    pub fn remove(&mut self, name: &str) -> Option<OsString> {
        if let Some(value) = self.0.remove(name) {
            return Some(value);
        }
        if !cfg!(windows) {
            return None;
        }
        let key = self.0.keys().find(|key| key.eq_ignore_ascii_case(name))?.clone();
        self.0.remove(&key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &OsStr)> {
        self.0.iter().map(|(name, value)| (name.as_str(), value.as_os_str()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<K: Into<String>, V: Into<OsString>> FromIterator<(K, V)> for Environment {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        Self(iter.into_iter().map(|(name, value)| (name.into(), value.into())).collect())
    }
}
