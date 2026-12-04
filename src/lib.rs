//! 
//! One-node coin with four parts:
//! a ledger of blocks, a wallet that signs payments, a mempool of payments
//! waiting to be mined, and a miner that seals a block with proof of work.
//!
//! An account is a public key. Replaying the ledger produces balances.
//! Every block mints [`REWARD`] coins to the miner.

pub mod crypto;
pub mod ledger;
pub mod mempool;
pub mod miner;
pub mod node;
pub mod sync;
pub mod tx;
pub mod wallet;

pub const REWARD: u64 = 50;
pub const DIFFICULTY_BITS: u32 = 16;
pub const MAX_FUTURE_SECS: u64 = 2 * 60 * 60;
pub const GENESIS_PREV: &str = "0000000000000000000000000000000000000000000000000000000000000000";
