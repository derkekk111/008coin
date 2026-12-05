//! Payments that are valid but not in the ledger yet.

use std::fs;
use std::path::{Path, PathBuf};

use crate::tx::{self, State, Tx};

/// Payments that are valid but not in a block yet.
pub struct Mempool {
    path: PathBuf,
    txs: Vec<Tx>,
}

impl Mempool {
    /// Load the mempool file, or start empty.
    pub fn open(path: impl AsRef<Path>) -> crate::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let txs = if path.exists() {
            let text =
                fs::read_to_string(&path).map_err(|err| crate::Error::from(err.to_string()))?;
            if text.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&text)
                    .map_err(|err| crate::Error::from(format!("corrupt mempool: {err}")))?
            }
        } else {
            Vec::new()
        };
        Ok(Self { path, txs })
    }

    /// Every waiting payment, in arrival order.
    pub fn iter(&self) -> impl Iterator<Item = &Tx> {
        self.txs.iter()
    }

    /// How many payments are waiting.
    pub fn len(&self) -> usize {
        self.txs.len()
    }

    /// True when nothing is waiting.
    pub fn is_empty(&self) -> bool {
        self.txs.is_empty()
    }

    /// Next nonce for `account`, counting payments already waiting.
    pub fn next_nonce(&self, state: &State, account: &str) -> crate::Result<u64> {
        let mut preview = state.clone();
        for tx in &self.txs {
            tx::apply_payment(&mut preview, tx)?;
        }
        Ok(preview.nonces.get(account).copied().unwrap_or(0))
    }

    /// Accept a payment if it still validates against pending state.
    pub fn add(&mut self, tx: Tx, state: &State) -> crate::Result<()> {
        let mut preview = state.clone();
        for existing in &self.txs {
            tx::apply_payment(&mut preview, existing)?;
        }
        tx::apply_payment(&mut preview, &tx)?;
        self.txs.push(tx);
        self.save()
    }

    /// Drop payments the ledger has already taken or that no longer validate.
    pub fn reconcile(&mut self, state: &State) -> crate::Result<()> {
        let mut preview = state.clone();
        let mut kept = Vec::new();
        let before = self.txs.len();
        for tx in self.txs.drain(..) {
            let mut trial = preview.clone();
            if tx::apply_payment(&mut trial, &tx).is_ok() {
                preview = trial;
                kept.push(tx);
            }
        }
        self.txs = kept;
        if self.txs.len() != before {
            self.save()?;
        }
        Ok(())
    }

    fn save(&self) -> crate::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| crate::Error::from(err.to_string()))?;
        }
        let text = serde_json::to_string_pretty(&self.txs)
            .map_err(|err| crate::Error::from(err.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text + "\n").map_err(|err| crate::Error::from(err.to_string()))?;
        fs::rename(&tmp, &self.path).map_err(|err| crate::Error::from(err.to_string()))
    }
}
