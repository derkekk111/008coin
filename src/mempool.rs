//! Payments that are valid but not in the ledger yet.

use std::fs;
use std::path::{Path, PathBuf};

use crate::tx::{self, State, Tx};

pub struct Mempool {
    path: PathBuf,
    txs: Vec<Tx>,
}

impl Mempool {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        let txs = if path.exists() {
            let text = fs::read_to_string(&path).map_err(|err| err.to_string())?;
            if text.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&text).map_err(|err| format!("corrupt mempool: {err}"))?
            }
        } else {
            Vec::new()
        };
        Ok(Self { path, txs })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tx> {
        self.txs.iter()
    }

    pub fn len(&self) -> usize {
        self.txs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.txs.is_empty()
    }

    /// Next nonce for `account`, counting payments already waiting.
    pub fn next_nonce(&self, state: &State, account: &str) -> Result<u64, String> {
        let mut preview = state.clone();
        for tx in &self.txs {
            tx::apply_payment(&mut preview, tx)?;
        }
        Ok(preview.nonces.get(account).copied().unwrap_or(0))
    }

    pub fn add(&mut self, tx: Tx, state: &State) -> Result<(), String> {
        let mut preview = state.clone();
        for existing in &self.txs {
            tx::apply_payment(&mut preview, existing)?;
        }
        tx::apply_payment(&mut preview, &tx)?;
        self.txs.push(tx);
        self.save()
    }

    /// Drop payments the ledger has already taken or that no longer validate.
    pub fn reconcile(&mut self, state: &State) -> Result<(), String> {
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

    fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let text = serde_json::to_string_pretty(&self.txs).map_err(|err| err.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, text + "\n").map_err(|err| err.to_string())?;
        fs::rename(&tmp, &self.path).map_err(|err| err.to_string())
    }
}
