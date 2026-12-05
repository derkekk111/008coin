//! Sign-in. Each wallet name can have a password, saved salted and hashed in
//! `accounts.json` next to `wallets.json`. Signing in gives the browser a random
//! session token in a cookie; the server remembers which wallet each token is for.
//!
//! The server still holds every private key, like an exchange does. A password
//! only decides which wallet a browser may send from and mine to.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use coin::crypto::{random_hex, sha256_hex};
use serde::{Deserialize, Serialize};

/// Hash this many times so guessing passwords from a stolen file is slow.
/// Real sites use a slow hash made for passwords, like argon2 or bcrypt.
const ROUNDS: u32 = 20_000;
const MIN_PASSWORD: usize = 8;

#[derive(Serialize, Deserialize)]
struct Stored {
    salt: String,
    hash: String,
}

struct Accounts {
    path: PathBuf,
    passwords: BTreeMap<String, Stored>,
    /// session token -> wallet name. Kept in memory, so a restart signs everyone out.
    sessions: HashMap<String, String>,
}

static ACCOUNTS: OnceLock<Mutex<Accounts>> = OnceLock::new();

pub fn init(datadir: &std::path::Path) -> Result<(), String> {
    let path = datadir.join("accounts.json");
    let passwords = match fs::read_to_string(&path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|err| format!("corrupt accounts file: {err}"))?
        }
        Err(_) => BTreeMap::new(),
    };
    let _ = ACCOUNTS.set(Mutex::new(Accounts {
        path,
        passwords,
        sessions: HashMap::new(),
    }));
    Ok(())
}

fn accounts() -> std::sync::MutexGuard<'static, Accounts> {
    ACCOUNTS
        .get()
        .expect("accounts::init not called")
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn hash(salt: &str, password: &str) -> String {
    let mut h = sha256_hex(format!("{salt}:{password}").as_bytes());
    for _ in 0..ROUNDS {
        h = sha256_hex(h.as_bytes());
    }
    h
}

pub fn has_password(name: &str) -> bool {
    accounts().passwords.contains_key(name)
}

pub fn check_new_password(password: &str) -> Result<(), String> {
    if password.len() < MIN_PASSWORD {
        return Err(format!(
            "password must be at least {MIN_PASSWORD} characters"
        ));
    }
    Ok(())
}

/// Give a wallet its first password. Refuses if it already has one.
pub fn set_password(name: &str, password: &str) -> Result<(), String> {
    check_new_password(password)?;
    let salt = random_hex();
    let stored = Stored {
        hash: hash(&salt, password),
        salt,
    };
    let mut accounts = accounts();
    if accounts.passwords.contains_key(name) {
        return Err(format!("{name} already has an account; sign in instead"));
    }
    accounts.passwords.insert(name.to_string(), stored);
    let text = serde_json::to_string_pretty(&accounts.passwords).map_err(|err| err.to_string())?;
    let tmp = accounts.path.with_extension("json.tmp");
    fs::write(&tmp, text + "\n").map_err(|err| err.to_string())?;
    fs::rename(&tmp, &accounts.path).map_err(|err| err.to_string())
}

pub fn check(name: &str, password: &str) -> bool {
    let saved = accounts()
        .passwords
        .get(name)
        .map(|s| (s.salt.clone(), s.hash.clone()));
    match saved {
        Some((salt, saved_hash)) => hash(&salt, password) == saved_hash,
        None => false,
    }
}

pub fn start_session(name: &str) -> String {
    let token = random_hex();
    accounts().sessions.insert(token.clone(), name.to_string());
    token
}

pub fn end_session(token: &str) {
    accounts().sessions.remove(token);
}

pub fn user(token: &str) -> Option<String> {
    accounts().sessions.get(token).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_must_be_at_least_eight_characters() {
        assert!(check_new_password("short").is_err());
        assert!(check_new_password("longenough").is_ok());
    }

    #[test]
    fn hash_is_stable_and_password_sensitive() {
        assert_eq!(hash("salt", "secret"), hash("salt", "secret"));
        assert_ne!(hash("salt", "secret"), hash("salt", "other"));
        assert_ne!(hash("salt", "secret"), hash("other", "secret"));
    }
}
