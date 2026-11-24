//! macOS preferences through CFPreferences, the same path `defaults` and System Settings use, so `cfprefsd`'s
//! cache stays coherent (editing plist files directly does not).
//!
//! `NSGlobalDomain` means the global domain (`kCFPreferencesAnyApplication`). Every call is for the current user;
//! `current_host` selects `-currentHost` (ByHost) preferences.

use rig_model::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    pub current_host: bool,
}

impl Scope {
    pub const ANY_HOST: Scope = Scope { current_host: false };
    pub const CURRENT_HOST: Scope = Scope { current_host: true };
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{domains, keys, read, write};

#[cfg(not(target_os = "macos"))]
mod other {
    use super::*;
    pub fn read(_: &str, _: &str, _: Scope) -> Option<Value> {
        None
    }
    pub fn write(_: &str, _: &str, _: Option<&Value>, _: Scope) -> Result<(), String> {
        Err("preferences are only supported on macOS".into())
    }
    pub fn keys(_: &str, _: Scope) -> Vec<String> {
        Vec::new()
    }
    pub fn domains(_: Scope) -> Vec<String> {
        Vec::new()
    }
}
#[cfg(not(target_os = "macos"))]
pub use other::{domains, keys, read, write};

/// Every key and value in a domain.
pub fn snapshot(domain: &str, scope: Scope) -> std::collections::BTreeMap<String, Value> {
    keys(domain, scope).into_iter().filter_map(|k| read(domain, &k, scope).map(|v| (k, v))).collect()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Uses a throwaway domain and removes it; never touches real settings.
    #[test]
    fn round_trips_values_in_a_scratch_domain() {
        let domain = format!("dev.rig.test.prefs-{}", std::process::id());
        let values = [
            ("b", Value::Bool(true)),
            ("i", Value::Int(42)),
            ("f", Value::Float(2.5)),
            ("s", Value::String("hello".into())),
            ("a", Value::Array(vec![Value::Int(1), Value::String("x".into())])),
            ("d", Value::Dict(BTreeMap::from([("k".into(), Value::Float(1.0)), ("n".into(), Value::Bool(false))]))),
            ("data", Value::Data(vec![1, 2, 3])),
        ];
        for scope in [Scope::ANY_HOST, Scope::CURRENT_HOST] {
            for (k, v) in &values {
                write(&domain, k, Some(v), scope).unwrap();
            }
            for (k, v) in &values {
                assert_eq!(read(&domain, k, scope).as_ref(), Some(v), "{k} {scope:?}");
            }
            let mut ks = keys(&domain, scope);
            ks.sort();
            assert_eq!(ks, ["a", "b", "d", "data", "f", "i", "s"]);
            for (k, _) in &values {
                write(&domain, k, None, scope).unwrap();
            }
            assert_eq!(read(&domain, "i", scope), None);
            assert!(keys(&domain, scope).is_empty());
        }
        // The other scope was not affected along the way, and the domain is now empty.
        let _ = std::fs::remove_file(std::env::var("HOME").unwrap() + &format!("/Library/Preferences/{domain}.plist"));
    }

    #[test]
    fn reads_the_global_domain() {
        // Every Mac has some global preferences; reading them must not fail.
        assert!(!keys("NSGlobalDomain", Scope::ANY_HOST).is_empty());
    }
}
