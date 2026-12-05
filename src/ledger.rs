//! The ledger is an append-only file of blocks.
//! The tip is the latest block. Balances are the result of replaying it.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::crypto::{self, sha256_hex};
use crate::tx::{self, State, Tx};
use crate::{
    DIFFICULTY_BITS, GENESIS_PREV, MAX_BITS, MAX_BLOCK_TXS, MAX_FUTURE_SECS, RETARGET_EVERY,
    TARGET_BLOCK_SECS,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Fields that get hashed for proof of work.
pub struct Header {
    pub prev: String,
    pub tx_hash: String,
    pub time: u64,
    pub nonce: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A sealed block: header plus its transactions.
pub struct Block {
    pub header: Header,
    pub txs: Vec<Tx>,
}

/// On-disk chain of blocks and the balances they imply.
pub struct Ledger {
    path: PathBuf,
    blocks: Vec<Block>,
    state: State,
    /// Difficulty of the newest block.
    bits: u32,
    /// Total proof of work in the chain: each block adds 2^bits.
    work: u64,
}

impl Ledger {
    /// Load a ledger file, checking every block from the start.
    pub fn open(path: impl AsRef<Path>) -> crate::Result<Self> {
        let mut ledger = Self::empty(path.as_ref().to_path_buf());
        if !ledger.path.exists() {
            return Ok(ledger);
        }
        let text =
            fs::read_to_string(&ledger.path).map_err(|err| crate::Error::from(err.to_string()))?;
        if text.is_empty() {
            return Ok(ledger);
        }
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                return Err(crate::Error::from(format!(
                    "corrupt ledger at line {}",
                    index + 1
                )));
            }
            let block: Block = serde_json::from_str(line).map_err(|err| {
                crate::Error::from(format!("corrupt ledger at line {}: {err}", index + 1))
            })?;
            ledger.ingest(block, false, now())?;
        }
        Ok(ledger)
    }

    fn empty(path: PathBuf) -> Self {
        Self {
            path,
            blocks: Vec::new(),
            state: State::default(),
            bits: DIFFICULTY_BITS,
            work: 0,
        }
    }

    /// Total proof of work in the chain: each block adds `2^bits`.
    pub fn work(&self) -> u64 {
        self.work
    }

    /// How many zero bits the next block needs. Every [`RETARGET_EVERY`] blocks it
    /// looks at how long the last ones took: much too fast adds a bit (twice the
    /// work), much too slow removes one.
    pub fn next_bits(&self) -> u32 {
        let height = self.blocks.len();
        if height == 0 || !height.is_multiple_of(RETARGET_EVERY) {
            return self.bits;
        }
        let first = self.blocks[height - RETARGET_EVERY].header.time;
        let last = self.blocks[height - 1].header.time;
        let took = last.saturating_sub(first);
        let expected = TARGET_BLOCK_SECS * (RETARGET_EVERY as u64 - 1);
        if took < expected / 2 {
            (self.bits + 1).min(MAX_BITS)
        } else if took > expected * 2 {
            (self.bits - 1).max(DIFFICULTY_BITS)
        } else {
            self.bits
        }
    }

    /// Confirmed balances and nonces after replaying every block.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Every block from genesis to tip.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Height of the next block. INIT/Genesis is height 0.
    pub fn next_height(&self) -> u64 {
        self.blocks.len() as u64
    }

    /// Hash of the newest block, if any.
    pub fn tip(&self) -> Option<String> {
        self.blocks.last().map(block_hash)
    }

    /// Unix time of the newest block, if any.
    pub fn tip_time(&self) -> Option<u64> {
        self.blocks.last().map(|block| block.header.time)
    }

    /// Confirmed balance of a public key.
    pub fn balance(&self, public_key: &str) -> u64 {
        self.state.balances.get(public_key).copied().unwrap_or(0)
    }

    /// Check and save one new block that extends the tip.
    pub fn append(&mut self, block: Block) -> crate::Result<String> {
        self.ingest(block, true, now())
    }

    /// Switch to a different chain with more work. Every block is checked first;
    /// if any fails, nothing changes. Then the file is rewritten in one rename.
    pub fn replace(&mut self, blocks: Vec<Block>) -> crate::Result<()> {
        let mut fresh = Self::empty(self.path.clone());
        let now = now();
        for block in blocks {
            fresh.ingest(block, false, now)?;
        }
        if fresh.work <= self.work {
            return Err("that chain has no more work than ours".into());
        }
        let mut text = String::new();
        for block in &fresh.blocks {
            text.push_str(
                &serde_json::to_string(block).map_err(|err| crate::Error::from(err.to_string()))?,
            );
            text.push('\n');
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        fs::write(&tmp, text).map_err(|err| crate::Error::from(err.to_string()))?;
        fs::rename(&tmp, &self.path).map_err(|err| crate::Error::from(err.to_string()))?;
        *self = fresh;
        Ok(())
    }

    fn ingest(&mut self, block: Block, persist: bool, now: u64) -> crate::Result<String> {
        let parent_hash = self.tip();
        let parent_time = self.tip_time();
        let height = self.next_height();
        let bits = self.next_bits();
        let state = validate(
            &block,
            parent_hash.as_deref(),
            parent_time,
            height,
            bits,
            &self.state,
            now,
        )?;
        let hash = block_hash(&block);
        if persist {
            self.persist(&block)?;
        }
        self.blocks.push(block);
        self.state = state;
        self.bits = bits;
        self.work = self.work.saturating_add(1 << bits);
        Ok(hash)
    }

    fn persist(&self, block: &Block) -> crate::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| crate::Error::from(err.to_string()))?;
        }
        let line =
            serde_json::to_string(block).map_err(|err| crate::Error::from(err.to_string()))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|err| crate::Error::from(err.to_string()))?;
        writeln!(file, "{line}").map_err(|err| crate::Error::from(err.to_string()))?;
        file.flush()
            .map_err(|err| crate::Error::from(err.to_string()))?;
        Ok(())
    }
}

/// SHA-256 of the header fields.
pub fn header_hash(header: &Header) -> String {
    sha256_hex(header_bytes(header).as_bytes())
}

/// SHA-256 of the block's header.
pub fn block_hash(block: &Block) -> String {
    header_hash(&block.header)
}

fn header_bytes(header: &Header) -> String {
    format!(
        "prev={}\ntx_hash={}\ntime={}\nnonce={}",
        header.prev, header.tx_hash, header.time, header.nonce
    )
}

fn validate(
    block: &Block,
    parent_hash: Option<&str>,
    parent_time: Option<u64>,
    height: u64,
    bits: u32,
    state: &State,
    now: u64,
) -> crate::Result<State> {
    let expected_prev = parent_hash.unwrap_or(GENESIS_PREV);
    if block.header.prev != expected_prev {
        return Err("block does not extend the tip".into());
    }
    if block.txs.is_empty() {
        return Err("empty block".into());
    }
    if block.txs.len() > MAX_BLOCK_TXS + 1 {
        return Err("too many payments in block".into());
    }
    if tx::tx_root(&block.txs) != block.header.tx_hash {
        return Err("transaction hash mismatch".into());
    }
    if !crypto::under_target(&block_hash(block), bits) {
        return Err("proof of work is invalid".into());
    }
    if let Some(parent_time) = parent_time {
        if block.header.time < parent_time {
            return Err("block timestamp before parent".into());
        }
    }
    if block.header.time > now.saturating_add(MAX_FUTURE_SECS) {
        return Err("block timestamp too far in the future".into());
    }
    let mut fees: u64 = 0;
    for tx in block.txs.iter().skip(1) {
        fees = fees
            .checked_add(tx.fee)
            .ok_or_else(|| crate::Error::from("fee overflow"))?;
    }
    let mut next = state.clone();
    tx::apply_reward(&mut next, &block.txs[0], height, fees)?;
    for tx in block.txs.iter().skip(1) {
        tx::apply_payment(&mut next, tx)?;
    }
    Ok(next)
}

/// Current unix time in seconds.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}
