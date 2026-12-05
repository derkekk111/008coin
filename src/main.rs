//! The `coin` command-line tool. Arguments are parsed with [`clap`].

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use coin::node::Node;

/// A small proof-of-work coin for the CMU Rust StuCo (98-008).
#[derive(Parser)]
#[command(name = "coin", version, about, long_about = None)]
struct Cli {
    /// Folder for the ledger, mempool, and wallets. Default: ./data
    #[arg(long, global = true, default_value = "data")]
    datadir: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create a key pair and save it under this name
    New { name: String },
    /// Print a wallet's public key
    Address { name: String },
    /// Print a wallet's confirmed balance
    Balance { name: String },
    /// Sign a payment into the mempool; the fee goes to the miner
    Send {
        from: String,
        to: String,
        amount: u64,
        #[arg(default_value_t = 0)]
        fee: u64,
    },
    /// Print a signed payment as JSON for POST /api/tx
    Sign {
        from: String,
        to: String,
        amount: u64,
        nonce: u64,
        #[arg(default_value_t = 0)]
        fee: u64,
    },
    /// List payments waiting to be mined
    Pending,
    /// Seal a block; the reward pays this wallet
    Mine { name: String },
    /// Print the ledger
    Chain,
    /// Download new blocks from http://host:port
    Sync { peer: String },
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

fn run() -> coin::Result<()> {
    let cli = Cli::parse();
    let mut app = Node::open(&cli.datadir)?;
    match cli.command {
        Commands::New { name } => {
            let wallet = app.wallets.create(&name)?;
            println!("name: {}", wallet.name);
            println!("address: {}", wallet.public);
        }
        Commands::Address { name } => {
            println!("{}", app.wallets.get(&name)?.public);
        }
        Commands::Balance { name } => {
            let public = app.wallets.resolve(&name)?;
            println!("{}", app.ledger.balance(&public));
        }
        Commands::Send {
            from,
            to,
            amount,
            fee,
        } => {
            let tx = app.send(&from, &to, amount, fee)?;
            println!("txid: {}", tx.id());
            println!("status: mempool");
        }
        Commands::Sign {
            from,
            to,
            amount,
            nonce,
            fee,
        } => {
            let to_public = app.wallets.resolve(&to)?;
            let tx = app
                .wallets
                .get(&from)?
                .sign_payment_with_fee(&to_public, amount, fee, nonce)?;
            println!("{}", serde_json::to_string(&tx)?);
        }
        Commands::Mine { name } => {
            let (hash, height) = app.mine(&name)?;
            println!("mined: {hash}");
            println!("height: {height}");
            println!(
                "reward: {}",
                app.ledger.blocks()[height as usize].txs[0].amount
            );
            println!("difficulty: {} bits", app.ledger.next_bits());
        }
        Commands::Pending => {
            if app.mempool.is_empty() {
                println!("pending: 0");
            }
            for tx in app.mempool.iter() {
                println!(
                    "{} -> {} amount {} fee {} nonce {} txid {}",
                    app.wallets.label(&tx.from),
                    app.wallets.label(&tx.to),
                    tx.amount,
                    tx.fee,
                    tx.nonce,
                    tx.id()
                );
            }
        }
        Commands::Sync { peer } => {
            let synced = coin::sync::sync(&mut app, &peer)?;
            println!("added: {}", synced.added);
            println!("dropped: {}", synced.dropped);
            println!("height: {}", app.ledger.next_height() as i64 - 1);
        }
        Commands::Chain => print_chain(&app),
    }
    Ok(())
}

fn print_chain(app: &Node) {
    let tip = app.ledger.tip().unwrap_or_else(|| "-".into());
    let count = app.ledger.blocks().len();
    println!("blocks: {count}");
    println!(
        "height: {}",
        if count == 0 {
            "-".into()
        } else {
            (count - 1).to_string()
        }
    );
    println!("tip: {tip}");
    for (height, block) in app.ledger.blocks().iter().enumerate() {
        println!(
            "[{height}] {} txs={} nonce={} time={}",
            coin::ledger::block_hash(block),
            block.txs.len(),
            block.header.nonce,
            block.header.time
        );
    }
}
