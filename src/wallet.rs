//! A wallet holds private keys and signs payments. The ledger stores only public keys.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::crypto;
use crate::tx::Tx;

#[derive(Clone, Serialize, Deserialize)]
struct Stored {
    private: String,
    public: String,
}

#[derive(Clone)]
/// A named key pair that can sign payments.
pub struct Wallet {
    pub name: String,
    private: String,
    pub public: String,
}

impl Wallet {
    /// Sign a payment with fee 0.
    pub fn sign_payment(&self, to: &str, amount: u64, nonce: u64) -> crate::Result<Tx> {
        self.sign_payment_with_fee(to, amount, 0, nonce)
    }

    /// Sign a payment that may include a miner fee.
    pub fn sign_payment_with_fee(
        &self,
        to: &str,
        amount: u64,
        fee: u64,
        nonce: u64,
    ) -> crate::Result<Tx> {
        if !crypto::is_pubkey(to) {
            return Err("invalid public key".into());
        }
        if amount == 0 {
            return Err("invalid amount".into());
        }
        let public = crypto::public_from_private(&self.private)?;
        if public != self.public {
            return Err("wallet public key does not match private key".into());
        }
        let mut tx = Tx {
            from: public,
            to: to.to_string(),
            amount,
            fee,
            nonce,
            signature: String::new(),
        };
        tx.signature = crypto::sign(&self.private, &tx.signing_bytes())?;
        Ok(tx)
    }
}

/// A named key pair that can sign payments.
pub struct Wallets {
    path: PathBuf,
    keys: BTreeMap<String, Wallet>,
}

impl Wallets {
    /// Load wallets from disk, or start empty if the file is missing.
    pub fn open(path: impl AsRef<Path>) -> crate::Result<Self> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            return Ok(Self {
                path,
                keys: BTreeMap::new(),
            });
        }
        let text = fs::read_to_string(&path).map_err(|err| crate::Error::from(err.to_string()))?;
        let stored: BTreeMap<String, Stored> = serde_json::from_str(&text)
            .map_err(|err| crate::Error::from(format!("corrupt wallet file: {err}")))?;
        let mut keys = BTreeMap::new();
        for (name, entry) in stored {
            check_name(&name)?;
            let public = crypto::public_from_private(&entry.private)?;
            if public != entry.public {
                return Err(crate::Error::from(format!(
                    "wallet {name} public key does not match private key"
                )));
            }
            keys.insert(
                name.clone(),
                Wallet {
                    name,
                    private: entry.private,
                    public,
                },
            );
        }
        Ok(Self { path, keys })
    }

    /// Make a new key pair and save it under `name`.
    pub fn create(&mut self, name: &str) -> crate::Result<&Wallet> {
        check_name(name)?;
        if self.keys.contains_key(name) {
            return Err(crate::Error::from(format!("wallet {name} already exists")));
        }
        let (private, public) = crypto::generate_keypair();
        self.keys.insert(
            name.to_string(),
            Wallet {
                name: name.to_string(),
                private,
                public,
            },
        );
        self.save()?;
        Ok(self.keys.get(name).expect("just inserted"))
    }

    /// Look up a wallet by name.
    pub fn get(&self, name: &str) -> crate::Result<&Wallet> {
        self.keys
            .get(name)
            .ok_or_else(|| crate::Error::from(format!("no wallet named {name}")))
    }

    /// Every wallet, in name order.
    pub fn iter(&self) -> impl Iterator<Item = &Wallet> {
        self.keys.values()
    }

    /// A local wallet name, or a raw public key.
    pub fn resolve(&self, name_or_key: &str) -> crate::Result<String> {
        if let Some(wallet) = self.keys.get(name_or_key) {
            return Ok(wallet.public.clone());
        }
        if crypto::is_pubkey(name_or_key) {
            return Ok(name_or_key.to_string());
        }
        Err(crate::Error::from(format!("no wallet named {name_or_key}")))
    }

    /// A local wallet name for this public key, or the key itself.
    pub fn label(&self, public_key: &str) -> String {
        self.keys
            .values()
            .find(|wallet| wallet.public == public_key)
            .map(|wallet| wallet.name.clone())
            .unwrap_or_else(|| public_key.to_string())
    }

    fn save(&self) -> crate::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| crate::Error::from(err.to_string()))?;
        }
        let stored: BTreeMap<&str, Stored> = self
            .keys
            .iter()
            .map(|(name, wallet)| {
                (
                    name.as_str(),
                    Stored {
                        private: wallet.private.clone(),
                        public: wallet.public.clone(),
                    },
                )
            })
            .collect();
        let text = serde_json::to_string_pretty(&stored)
            .map_err(|err| crate::Error::from(err.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text + "\n").map_err(|err| crate::Error::from(err.to_string()))?;
        fs::rename(&tmp, &self.path).map_err(|err| crate::Error::from(err.to_string()))?;
        Ok(())
    }
}

fn check_name(name: &str) -> crate::Result<()> {
    if name.is_empty()
        || name.len() > 32
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("bad wallet name".into());
    }
    Ok(())
}
