//! A node is the ledger, mempool, and wallets of one data directory,
//! plus the commands the CLI and the web site share.

use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use crate::ledger::Ledger;
use crate::mempool::Mempool;
use crate::miner;
use crate::tx::{self, State, Tx};
use crate::wallet::Wallets;
use crate::GENESIS_PREV;

/// One data directory: ledger, mempool, and wallets.
pub struct Node {
    pub ledger: Ledger,
    pub mempool: Mempool,
    pub wallets: Wallets,
}

impl Node {
    /// Open or create the data directory.
    pub fn open(dir: impl AsRef<Path>) -> crate::Result<Self> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir).map_err(|err| crate::Error::from(err.to_string()))?;
        let ledger = Ledger::open(dir.join("ledger.jsonl"))?;
        let mut mempool = Mempool::open(dir.join("mempool.json"))?;
        mempool.reconcile(ledger.state())?;
        let wallets = Wallets::open(dir.join("wallets.json"))?;
        Ok(Self {
            ledger,
            mempool,
            wallets,
        })
    }

    /// Sign a payment from wallet `from` into the mempool. Returns the signed payment.
    pub fn send(&mut self, from: &str, to: &str, amount: u64, fee: u64) -> crate::Result<Tx> {
        let from_wallet = self.wallets.get(from)?.clone();
        let to_public = self.wallets.resolve(to)?;
        let nonce = self
            .mempool
            .next_nonce(self.ledger.state(), &from_wallet.public)?;
        let tx = from_wallet.sign_payment_with_fee(&to_public, amount, fee, nonce)?;
        self.mempool.add(tx.clone(), self.ledger.state())?;
        Ok(tx)
    }

    /// Accept a payment that was signed somewhere else. Returns the txid.
    pub fn submit(&mut self, tx: Tx) -> crate::Result<String> {
        let id = tx.id();
        self.mempool.add(tx, self.ledger.state())?;
        Ok(id)
    }

    /// The nonce the next payment from `account` must use, counting pending ones.
    pub fn next_nonce(&self, account: &str) -> crate::Result<u64> {
        self.mempool.next_nonce(self.ledger.state(), account)
    }

    /// Mine one block paying wallet `name`. Returns the block hash and height.
    pub fn mine(&mut self, name: &str) -> crate::Result<(String, u64)> {
        let public = self.wallets.get(name)?.public.clone();
        miner::seal(&mut self.ledger, &mut self.mempool, &public)
    }

    /// Ledger state with every pending payment applied.
    pub fn pending_state(&self) -> crate::Result<State> {
        let mut preview = self.ledger.state().clone();
        for tx in self.mempool.iter() {
            tx::apply_payment(&mut preview, tx)?;
        }
        Ok(preview)
    }
}

/// Like [`Node::mine`], but the proof-of-work search runs without holding the lock.
/// If another block lands meanwhile, the template is rebuilt and mining restarts.
pub fn mine_shared(node: &Mutex<Node>, name: &str) -> crate::Result<(String, u64)> {
    for _ in 0..10 {
        let template = {
            let node = lock(node);
            let public = node.wallets.get(name)?.public.clone();
            miner::template(&node.ledger, &node.mempool, &public)?
        };
        let block = miner::mine_block(&template.prev, template.txs, template.time, template.bits);
        let mut guard = lock(node);
        let node = &mut *guard;
        if node.ledger.tip().as_deref().unwrap_or(GENESIS_PREV) != template.prev {
            continue;
        }
        let hash = node.ledger.append(block)?;
        node.mempool.reconcile(node.ledger.state())?;
        return Ok((hash, template.height));
    }
    Err("tip kept moving while mining; try again".into())
}

/// Lock the shared node, recovering from a poisoned mutex.
pub fn lock(node: &Mutex<Node>) -> MutexGuard<'_, Node> {
    node.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
