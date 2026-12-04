//! The ledger is an append-only file of blocks.
//! The tip is the latest block. Balances are the result of replaying it.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::crypto::{self, sha256_hex};
use crate::tx::{self, State, Tx};
use crate::{GENESIS_PREV, MAX_FUTURE_SECS};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub prev: String,
    pub tx_hash: String,
    pub time: u64,
    pub nonce: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub header: Header,
    pub txs: Vec<Tx>,
}

pub struct Ledger {
    path: PathBuf,
    blocks: Vec<Block>,
    state: State,
}

impl Ledger {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        let mut ledger = Self {
            path,
            blocks: Vec::new(),
            state: State::default(),
        };
        if !ledger.path.exists() {
            return Ok(ledger);
        }
        let text = fs::read_to_string(&ledger.path).map_err(|err| err.to_string())?;
        if text.is_empty() {
            return Ok(ledger);
        }
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                return Err(format!("corrupt ledger at line {}", index + 1));
            }
            let block: Block = serde_json::from_str(line)
                .map_err(|err| format!("corrupt ledger at line {}: {err}", index + 1))?;
            ledger.ingest(block, false, now())?;
        }
        Ok(ledger)
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Height of the next block. INIT/Genesis is height 0.
    pub fn next_height(&self) -> u64 {
        self.blocks.len() as u64
    }

    pub fn tip(&self) -> Option<String> {
        self.blocks.last().map(block_hash)
    }

    pub fn tip_time(&self) -> Option<u64> {
        self.blocks.last().map(|block| block.header.time)
    }

    pub fn balance(&self, public_key: &str) -> u64 {
        self.state.balances.get(public_key).copied().unwrap_or(0)
    }

    pub fn append(&mut self, block: Block) -> Result<String, String> {
        self.ingest(block, true, now())
    }

    /// Switch to a different chain. Every block is checked first; if any fails,
    /// nothing changes. Then the file is rewritten in one rename.
    pub fn replace(&mut self, blocks: Vec<Block>) -> Result<(), String> {
        let mut fresh = Self {
            path: self.path.clone(),
            blocks: Vec::new(),
            state: State::default(),
        };
        let now = now();
        for block in blocks {
            fresh.ingest(block, false, now)?;
        }
        let mut text = String::new();
        for block in &fresh.blocks {
            text.push_str(&serde_json::to_string(block).map_err(|err| err.to_string())?);
            text.push('\n');
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        fs::write(&tmp, text).map_err(|err| err.to_string())?;
        fs::rename(&tmp, &self.path).map_err(|err| err.to_string())?;
        *self = fresh;
        Ok(())
    }

    fn ingest(&mut self, block: Block, persist: bool, now: u64) -> Result<String, String> {
        let parent_hash = self.tip();
        let parent_time = self.tip_time();
        let height = self.next_height();
        let state = validate(
            &block,
            parent_hash.as_deref(),
            parent_time,
            height,
            &self.state,
            now,
        )?;
        let hash = block_hash(&block);
        if persist {
            self.persist(&block)?;
        }
        self.blocks.push(block);
        self.state = state;
        Ok(hash)
    }

    fn persist(&self, block: &Block) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let line = serde_json::to_string(block).map_err(|err| err.to_string())?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|err| err.to_string())?;
        writeln!(file, "{line}").map_err(|err| err.to_string())?;
        file.flush().map_err(|err| err.to_string())?;
        Ok(())
    }
}

pub fn header_hash(header: &Header) -> String {
    sha256_hex(header_bytes(header).as_bytes())
}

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
    state: &State,
    now: u64,
) -> Result<State, String> {
    let expected_prev = parent_hash.unwrap_or(GENESIS_PREV);
    if block.header.prev != expected_prev {
        return Err("block does not extend the tip".into());
    }
    if block.txs.is_empty() {
        return Err("empty block".into());
    }
    if tx::tx_root(&block.txs) != block.header.tx_hash {
        return Err("transaction hash mismatch".into());
    }
    if !crypto::under_target(&block_hash(block)) {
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
    let mut next = state.clone();
    tx::apply_reward(&mut next, &block.txs[0], height)?;
    for tx in block.txs.iter().skip(1) {
        tx::apply_payment(&mut next, tx)?;
    }
    Ok(next)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}
