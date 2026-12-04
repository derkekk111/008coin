//! Commands: new, address, balance, send, sign, mine, pending, chain, sync.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use coin::node::Node;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let dir = if args.first().map(String::as_str) == Some("--datadir") {
        args.remove(0);
        if args.is_empty() {
            return Err("missing datadir path".into());
        }
        PathBuf::from(args.remove(0))
    } else {
        PathBuf::from("data")
    };
    let cmd = args.first().map(String::as_str).unwrap_or("");
    if cmd.is_empty() || cmd == "help" || cmd == "--help" {
        print_help();
        return Ok(());
    }
    let mut app = Node::open(&dir)?;
    match cmd {
        "new" => {
            let name = arg(&args, 1, "name")?;
            let wallet = app.wallets.create(name)?;
            println!("name: {}", wallet.name);
            println!("address: {}", wallet.public);
        }
        "address" => {
            let name = arg(&args, 1, "name")?;
            println!("{}", app.wallets.get(name)?.public);
        }
        "balance" => {
            let who = arg(&args, 1, "name")?;
            let public = app.wallets.resolve(who)?;
            println!("{}", app.ledger.balance(&public));
        }
        "send" => {
            let from = arg(&args, 1, "from")?;
            let to = arg(&args, 2, "to")?;
            let amount: u64 = arg(&args, 3, "amount")?
                .parse()
                .map_err(|_| "amount must be a positive integer")?;
            let id = app.send(from, to, amount)?;
            println!("txid: {id}");
            println!("status: mempool");
        }
        "sign" => {
            let from = arg(&args, 1, "from")?;
            let to = arg(&args, 2, "to")?;
            let amount: u64 = arg(&args, 3, "amount")?
                .parse()
                .map_err(|_| "amount must be a positive integer")?;
            let nonce: u64 = arg(&args, 4, "nonce")?
                .parse()
                .map_err(|_| "nonce must be a number")?;
            let to_public = app.wallets.resolve(to)?;
            let tx = app.wallets.get(from)?.sign_payment(&to_public, amount, nonce)?;
            println!("{}", serde_json::to_string(&tx).map_err(|err| err.to_string())?);
        }
        "mine" => {
            let name = arg(&args, 1, "name")?;
            let (hash, height) = app.mine(name)?;
            println!("mined: {hash}");
            println!("height: {height}");
            println!("reward: {}", coin::REWARD);
        }
        "pending" => {
            if app.mempool.is_empty() {
                println!("pending: 0");
            }
            for tx in app.mempool.iter() {
                println!(
                    "{} -> {} amount {} nonce {} txid {}",
                    app.wallets.label(&tx.from),
                    app.wallets.label(&tx.to),
                    tx.amount,
                    tx.nonce,
                    tx.id()
                );
            }
        }
        "sync" => {
            let peer = arg(&args, 1, "peer url")?;
            let synced = coin::sync::sync(&mut app, peer)?;
            println!("added: {}", synced.added);
            println!("dropped: {}", synced.dropped);
            println!("height: {}", app.ledger.next_height() as i64 - 1);
        }
        "chain" => print_chain(&app),
        _ => {
            print_help();
            return Err(format!("unknown command {cmd}"));
        }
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

fn arg<'a>(args: &'a [String], index: usize, name: &str) -> Result<&'a str, String> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {name}"))
}

fn print_help() {
    println!(
        "\
coin new <name>                 create a key
coin address <name>             print the public key
coin balance <name>             confirmed balance
coin send <from> <to> <amount>  sign a payment into the mempool
coin sign <from> <to> <amount> <nonce>
                                print a signed payment as JSON for POST /api/tx
coin pending                    list payments waiting to be mined
coin mine <name>                seal a block, reward pays this wallet
coin chain                      print the ledger
coin sync <peer>                download new blocks from http://host:port

--datadir <path> may come before the command. Default directory is ./data.
<to> may be a wallet name or a public key."
    );
}
