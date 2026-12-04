//! A payment moves coins from one public key to another.
//! The reward transaction mints new coins and is not signed.

use serde::{Deserialize, Serialize};

use crate::crypto::{self, sha256_hex};
use crate::REWARD;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tx {
    pub from: String,
    pub to: String,
    pub amount: u64,
    pub nonce: u64,
    pub signature: String,
}

impl Tx {
    pub fn reward(to: &str, height: u64) -> Self {
        Self {
            from: "coinbase".into(),
            to: to.into(),
            amount: REWARD,
            nonce: height,
            signature: String::new(),
        }
    }

    /// Bytes the sender signs. The signature itself is not included.
    pub fn signing_bytes(&self) -> Vec<u8> {
        format!(
            "from={}\nto={}\namount={}\nnonce={}",
            self.from, self.to, self.amount, self.nonce
        )
        .into_bytes()
    }

    /// Bytes committed in the block, including the signature.
    pub fn committed_bytes(&self) -> Vec<u8> {
        format!(
            "{}\nsignature={}",
            String::from_utf8(self.signing_bytes()).expect("ascii"),
            self.signature
        )
        .into_bytes()
    }

    pub fn id(&self) -> String {
        sha256_hex(&self.committed_bytes())
    }
}

pub fn tx_root(txs: &[Tx]) -> String {
    let mut body = String::new();
    for tx in txs {
        body.push_str(&tx.id());
        body.push('\n');
    }
    sha256_hex(body.as_bytes())
}

/// Balances and the next nonce for each account. Rebuilt from the ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub balances: std::collections::BTreeMap<String, u64>,
    pub nonces: std::collections::BTreeMap<String, u64>,
}

pub fn apply_reward(state: &mut State, tx: &Tx, height: u64) -> Result<(), String> {
    if tx.from != "coinbase" || !tx.signature.is_empty() {
        return Err("malformed reward".into());
    }
    if tx.amount != REWARD {
        return Err("bad reward".into());
    }
    if tx.nonce != height {
        return Err("reward height mismatch".into());
    }
    if !crypto::is_pubkey(&tx.to) {
        return Err("invalid public key".into());
    }
    credit(state, &tx.to, REWARD)
}

pub fn apply_payment(state: &mut State, tx: &Tx) -> Result<(), String> {
    if tx.from == "coinbase" {
        return Err("malformed transaction".into());
    }
    if !crypto::is_pubkey(&tx.from) || !crypto::is_pubkey(&tx.to) {
        return Err("invalid public key".into());
    }
    if tx.amount == 0 {
        return Err("invalid amount".into());
    }
    if !crypto::verify(&tx.from, &tx.signing_bytes(), &tx.signature) {
        return Err("bad signature".into());
    }
    let expected = state.nonces.get(&tx.from).copied().unwrap_or(0);
    if tx.nonce != expected {
        return Err(format!("bad nonce: expected {expected}"));
    }
    let balance = state.balances.get(&tx.from).copied().unwrap_or(0);
    if balance < tx.amount {
        return Err(format!(
            "insufficient funds: have {balance} need {}",
            tx.amount
        ));
    }
    if tx.from != tx.to {
        debit(state, &tx.from, tx.amount)?;
        credit(state, &tx.to, tx.amount)?;
    }
    state.nonces.insert(tx.from.clone(), expected + 1);
    Ok(())
}

fn credit(state: &mut State, account: &str, amount: u64) -> Result<(), String> {
    let balance = state.balances.get(account).copied().unwrap_or(0);
    let balance = balance.checked_add(amount).ok_or("balance overflow")?;
    state.balances.insert(account.to_string(), balance);
    Ok(())
}

fn debit(state: &mut State, account: &str, amount: u64) -> Result<(), String> {
    let balance = state.balances.get(account).copied().unwrap_or(0);
    let balance = balance.checked_sub(amount).ok_or("insufficient funds")?;
    state.balances.insert(account.to_string(), balance);
    Ok(())
}
