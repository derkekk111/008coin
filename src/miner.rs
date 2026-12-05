//! The miner packs the mempool into a block and searches for a nonce
//! whose header hash is under the target, then appends that block.

use crate::crypto;
use crate::ledger::{self, Block, Header, Ledger};
use crate::mempool::Mempool;
use crate::tx::{self, Tx};
use crate::{GENESIS_PREV, MAX_BLOCK_TXS};

/// Everything needed to mine the next block, before the nonce search.
pub struct Template {
    pub height: u64,
    pub prev: String,
    pub txs: Vec<Tx>,
    pub time: u64,
    pub bits: u32,
}

/// Mine one block. The reward pays `reward_to`. Returns the block hash and its height.
pub fn seal(
    ledger: &mut Ledger,
    mempool: &mut Mempool,
    reward_to: &str,
) -> crate::Result<(String, u64)> {
    let template = template(ledger, mempool, reward_to)?;
    let block = mine_block(&template.prev, template.txs, template.time, template.bits);
    let hash = ledger.append(block)?;
    mempool.reconcile(ledger.state())?;
    Ok((hash, template.height))
}

/// The reward plus the mempool payments that still apply, highest fee first.
pub fn template(ledger: &Ledger, mempool: &Mempool, reward_to: &str) -> crate::Result<Template> {
    if !crypto::is_pubkey(reward_to) {
        return Err(crate::Error::from("invalid public key"));
    }
    let height = ledger.next_height();
    let mut state = ledger.state().clone();
    tx::apply_reward(
        &mut state,
        &Tx::reward(reward_to, crate::reward_at(height), height),
        height,
        0,
    )?;

    // A sender's payments must go in nonce order, so a high-fee payment can wait
    // for a cheaper earlier one. Keep passing over the list until nothing else fits.
    let mut waiting: Vec<&Tx> = mempool.iter().collect();
    waiting.sort_by_key(|tx| std::cmp::Reverse(tx.fee));
    let mut payments = Vec::new();
    loop {
        let before = payments.len();
        waiting.retain(|tx| {
            if payments.len() >= MAX_BLOCK_TXS {
                return true;
            }
            let mut trial = state.clone();
            if tx::apply_payment(&mut trial, tx).is_err() {
                return true;
            }
            state = trial;
            payments.push((*tx).clone());
            false
        });
        if payments.len() == before {
            break;
        }
    }

    let fees: u64 = payments.iter().map(|tx| tx.fee).sum();
    let mut txs = vec![Tx::reward(
        reward_to,
        crate::reward_at(height) + fees,
        height,
    )];
    txs.extend(payments);

    let prev = ledger.tip().unwrap_or_else(|| GENESIS_PREV.to_string());
    let time = ledger::now().max(ledger.tip_time().unwrap_or(0));
    Ok(Template {
        height,
        prev,
        txs,
        time,
        bits: ledger.next_bits(),
    })
}

/// Search for a nonce whose header hash has `bits` leading zero bits.
pub fn mine_block(prev: &str, txs: Vec<Tx>, time: u64, bits: u32) -> Block {
    let tx_hash = tx::tx_root(&txs);
    let mut header = Header {
        prev: prev.to_string(),
        tx_hash,
        time,
        nonce: 0,
    };
    loop {
        if crypto::under_target(&ledger::header_hash(&header), bits) {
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
