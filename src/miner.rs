//! The miner packs the mempool into a block and searches for a nonce
//! whose header hash is under the target, then appends that block.

use crate::crypto;
use crate::ledger::{self, Block, Header, Ledger};
use crate::mempool::Mempool;
use crate::tx::{self, Tx};
use crate::GENESIS_PREV;

/// Everything needed to mine the next block, before the nonce search.
pub struct Template {
    pub height: u64,
    pub prev: String,
    pub txs: Vec<Tx>,
    pub time: u64,
}

/// Mine one block. The reward pays `reward_to`. Returns the block hash and its height.
pub fn seal(
    ledger: &mut Ledger,
    mempool: &mut Mempool,
    reward_to: &str,
) -> Result<(String, u64), String> {
    let template = template(ledger, mempool, reward_to)?;
    let block = mine_block(&template.prev, template.txs, template.time);
    let hash = ledger.append(block)?;
    mempool.reconcile(ledger.state())?;
    Ok((hash, template.height))
}

/// The reward plus every mempool payment that still applies on top of the tip.
pub fn template(ledger: &Ledger, mempool: &Mempool, reward_to: &str) -> Result<Template, String> {
    if !crypto::is_pubkey(reward_to) {
        return Err("invalid public key".into());
    }
    let height = ledger.next_height();
    let mut state = ledger.state().clone();
    let reward = Tx::reward(reward_to, height);
    tx::apply_reward(&mut state, &reward, height)?;

    let mut txs = vec![reward];
    for tx in mempool.iter() {
        let mut trial = state.clone();
        if tx::apply_payment(&mut trial, tx).is_ok() {
            state = trial;
            txs.push(tx.clone());
        }
    }

    let prev = ledger.tip().unwrap_or_else(|| GENESIS_PREV.to_string());
    let time = ledger::now().max(ledger.tip_time().unwrap_or(0));
    Ok(Template {
        height,
        prev,
        txs,
        time,
    })
}

pub fn mine_block(prev: &str, txs: Vec<Tx>, time: u64) -> Block {
    let tx_hash = tx::tx_root(&txs);
    let mut header = Header {
        prev: prev.to_string(),
        tx_hash,
        time,
        nonce: 0,
    };
    loop {
        if crypto::under_target(&ledger::header_hash(&header)) {
            return Block { header, txs };
        }
        match header.nonce.checked_add(1) {
            Some(nonce) => header.nonce = nonce,
            None => {
                header.time = header.time.saturating_add(1);
                header.nonce = 0;
            }
        }
    }
}
