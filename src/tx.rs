//! A payment moves coins from one public key to another, and may pay a fee
//! to whoever mines it. The reward transaction mints new coins and is not signed.

use serde::{Deserialize, Serialize};

use crate::crypto::{self, sha256_hex};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A payment or a mining reward.
pub struct Tx {
    pub from: String,
    pub to: String,
    pub amount: u64,
    /// Left out of the JSON when 0, so payments from before fees existed are unchanged.
    #[serde(default, skip_serializing_if = "is_zero")]
    /// Coins the sender pays the miner. Omitted from JSON when zero.
    pub fee: u64,
    pub nonce: u64,
    pub signature: String,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Tx {
    /// `amount` is the block's new coins plus every fee in it.
    pub fn reward(to: &str, amount: u64, height: u64) -> Self {
        Self {
            from: "coinbase".into(),
            to: to.into(),
            amount,
            fee: 0,
            nonce: height,
            signature: String::new(),
        }
    }

    /// Bytes the sender signs. The signature itself is not included.
    /// A fee of 0 adds nothing, so old signatures still check out.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut text = format!(
            "from={}\nto={}\namount={}\nnonce={}",
            self.from, self.to, self.amount, self.nonce
        );
        if self.fee > 0 {
            text.push_str(&format!("\nfee={}", self.fee));
        }
        text.into_bytes()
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

    /// Transaction id: SHA-256 of [`Self::committed_bytes`].
    pub fn id(&self) -> String {
        sha256_hex(&self.committed_bytes())
    }
}

/// Hash of every transaction id in a block, in order.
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
/// Balances and next nonces, rebuilt by replaying the ledger.
pub struct State {
    pub balances: std::collections::BTreeMap<String, u64>,
    pub nonces: std::collections::BTreeMap<String, u64>,
}

/// `fees` is the total fee of every payment in the block; the miner keeps them.
pub fn apply_reward(state: &mut State, tx: &Tx, height: u64, fees: u64) -> crate::Result<()> {
    if tx.from != "coinbase" || !tx.signature.is_empty() || tx.fee != 0 {
        return Err("malformed reward".into());
    }
    if Some(tx.amount) != crate::reward_at(height).checked_add(fees) {
        return Err("bad reward".into());
    }
    if tx.nonce != height {
        return Err("reward height mismatch".into());
    }
    if !crypto::is_pubkey(&tx.to) {
        return Err("invalid public key".into());
    }
    credit(state, &tx.to, tx.amount)
}

/// Move coins from sender to recipient after checking the signature.
pub fn apply_payment(state: &mut State, tx: &Tx) -> crate::Result<()> {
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
        return Err(crate::Error::from(format!(
            "bad nonce: expected {expected}"
        )));
    }
    let total = tx
        .amount
        .checked_add(tx.fee)
        .ok_or_else(|| crate::Error::from("amount overflow"))?;
    let balance = state.balances.get(&tx.from).copied().unwrap_or(0);
    if balance < total {
        return Err(crate::Error::from(format!(
            "insufficient funds: have {balance} need {total}"
        )));
    }
    debit(state, &tx.from, total)?;
    credit(state, &tx.to, tx.amount)?;
    state.nonces.insert(tx.from.clone(), expected + 1);
    Ok(())
}

fn credit(state: &mut State, account: &str, amount: u64) -> crate::Result<()> {
    let balance = state.balances.get(account).copied().unwrap_or(0);
    let balance = balance
        .checked_add(amount)
        .ok_or_else(|| crate::Error::from("balance overflow"))?;
    state.balances.insert(account.to_string(), balance);
    Ok(())
}

fn debit(state: &mut State, account: &str, amount: u64) -> crate::Result<()> {
    let balance = state.balances.get(account).copied().unwrap_or(0);
    let balance = balance
        .checked_sub(amount)
        .ok_or_else(|| crate::Error::from("insufficient funds"))?;
    state.balances.insert(account.to_string(), balance);
    Ok(())
}
