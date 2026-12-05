//! One-node coin with four parts:
//! a ledger of blocks, a wallet that signs payments, a mempool of payments
//! waiting to be mined, and a miner that seals a block with proof of work.
//!
//! An account is a public key. Replaying the ledger produces balances.
//! Every block mints [`reward_at`] coins to the miner, plus the fees in it.

pub mod crypto;
pub mod error;
pub mod ledger;
pub mod mempool;
pub mod miner;
pub mod node;
pub mod sync;
pub mod tx;
pub mod wallet;

pub use error::Error;

/// Shorthand for `Result<T, Error>` used throughout the library.
pub type Result<T> = std::result::Result<T, Error>;

/// Coins minted by the first block. Halves every [`HALVING_EVERY`] blocks.
pub const REWARD: u64 = 50;
/// How often the mining reward halves, in blocks.
pub const HALVING_EVERY: u64 = 100;

/// Zero bits a block hash needs at the start. Also the easiest it can ever get.
pub const DIFFICULTY_BITS: u32 = 16;
/// Every this many blocks, difficulty moves one bit toward [`TARGET_BLOCK_SECS`].
pub const RETARGET_EVERY: usize = 10;
/// Target seconds between blocks, used when retargeting difficulty.
pub const TARGET_BLOCK_SECS: u64 = 10;
/// Hard cap on proof-of-work difficulty.
pub const MAX_BITS: u32 = 40;

/// Payments per block, not counting the reward.
pub const MAX_BLOCK_TXS: usize = 100;

/// How far ahead of wall-clock time a block timestamp may be.
pub const MAX_FUTURE_SECS: u64 = 2 * 60 * 60;
/// Previous-block hash used by the first block in a chain.
pub const GENESIS_PREV: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// New coins in the block at `height`: 50, then 25, 12, 6, 3, 1, then 0 forever.
///
/// Added up, that caps the supply at 9,700 coins.
///
/// ```
/// assert_eq!(coin::reward_at(0), 50);
/// assert_eq!(coin::reward_at(100), 25);
/// assert_eq!(coin::reward_at(600), 0);
/// ```
pub fn reward_at(height: u64) -> u64 {
    let halvings = height / HALVING_EVERY;
    if halvings >= 64 {
        0
    } else {
        REWARD >> halvings
    }
}
