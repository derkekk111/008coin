# 008 coin

A small proof-of-work cryptocurrency written in Rust for the CMU Rust StuCo (98-008).
It has a ledger, signed payments, a mempool, a miner, a website with sign-in, a JSON API,
and nodes that find each other's blocks and agree on one chain.

It is a learning project. The keys in `data/` are fake and public. Don't use it for real money.

![Home page](docs/home.png)

## What's inside

| Path | What it is |
|---|---|
| `src/` | The coin library and the `coin` command-line tool (`clap`) |
| `src/error.rs` | Custom [`Error`](src/error.rs) with hand-written `Display` and `From` |
| `src/ledger.rs` | Blocks, the rules that check them, difficulty, and total work |
| `src/tx.rs` | Payments, fees, and the mining reward |
| `src/miner.rs` | Builds a block (highest fees first) and searches for the proof of work |
| `src/sync.rs` | Downloads blocks from another node and switches to the chain with more work |
| `proxy/` | The website and JSON API (and a basic HTTP proxy) |
| `proxy/src/accounts.rs` | Sign-in: hashed passwords and session cookies |
| `data/` | A small made-up chain so the site isn't empty |
| `tests/flow.rs` | Integration tests for the coin |
| `docs/` | Screenshots of the website |

## Requirements

Rust with `cargo` ([rustup.rs](https://rustup.rs)). Nothing else.

## Command line

Run these from the repo root. By default they use `./data`. Pass `--datadir <folder>` to use another folder.

```bash
cargo run -- new alice              # make a wallet (a key pair)
cargo run -- new bob
cargo run -- mine alice             # mine a block; alice gets the reward
cargo run -- balance alice          # 50
cargo run -- send alice bob 10      # pay bob 10; it waits until the next block
cargo run -- send alice bob 10 -- 2 # same, with a fee of 2 (see note below)
cargo run -- pending                # payments waiting to be mined
cargo run -- mine alice
cargo run -- balance bob            # 10 per confirmed payment
cargo run -- chain                  # list every block
cargo run -- help                   # every command, from clap
```

For `send` and `sign`, the optional fee is a positional argument after the required ones:

```bash
cargo run -- send alice bob 10 2
cargo run -- sign alice bob 5 0 1   # amount 5, nonce 0, fee 1
```

Other commands:

- **`address <name>`:** print a wallet's public key.
- **`sign <from> <to> <amount> <nonce> [fee]`:** sign a payment and print it as JSON, without sending it.
- **`sync <http://host:port>`:** download new blocks from a running node.

The command line reads `data/wallets.json` directly and does not ask for a password. Think of it as the node owner's admin tool.

## Website

```bash
cd proxy
cargo run
```

Open http://127.0.0.1:8080. It uses `../data`.

![Sign in](docs/signin.png)

Click **Sign in**, then **Create an account**. That makes you a new wallet with its own key pair. To try a demo wallet, create an account with one of the demo names (`maya`, `jordan`, `sam`, `riley`, `alex`, `priya`, `noah`). The first person to pick a name that has no password yet gets that wallet.

![Wallets](docs/wallets.png)

| Page | What it shows |
|---|---|
| `/` | What the coin is, plus live stats: height, supply, reward, difficulty |
| `/signin` | Sign in, or create an account |
| `/wallets` | Everyone's balance. Once signed in: your wallet, and forms to send coins (with a fee) and mine a block |
| `/pending` | Payments waiting to be mined |
| `/chain` | Every block, newest first |
| `/log` | Recent requests to the server |

Anyone can look at balances and blocks. Sending and mining need you to sign in, and always use your own wallet.

To use another port or data folder: `cargo run -- 127.0.0.1:8099 /tmp/coin-data`.

Stop the website before using the command line on the same data folder. Each keeps its own copy in memory, so running both at once makes them drift apart.

### How sign-in works

- Passwords are never saved. Each one gets a random salt and is hashed with SHA-256 20,000 times. Only the salt and hash go into `data/accounts.json`, which is in `.gitignore`.
- Signing in gives your browser a random token in a `session` cookie (`HttpOnly`, so page scripts can't read it). The server remembers which wallet each token belongs to.
- Sessions live in memory, so restarting the server signs everyone out.
- Forms posted from another website are refused.

## JSON API

For programs instead of people. The server never needs your private key: you sign on your own computer and send the result.

| Method and path | Returns |
|---|---|
| `GET /api/tip` | Height, hash, next difficulty, and total work |
| `GET /api/balance/<address>` | Confirmed balance |
| `GET /api/nonce/<address>` | The nonce for that address's next payment |
| `GET /api/block/<height>` | One block |
| `GET /api/mempool` | Payments waiting to be mined |
| `GET /api/peers` | The nodes this one talks to |
| `POST /api/tx` | Submit a signed payment from `coin sign` |
| `POST /api/announce` | `{"peer": url}`: that node has a new block, so go sync |

Sending a payment through the API:

```bash
MAYA=$(cargo run -q -- address maya)
curl http://127.0.0.1:8080/api/nonce/$MAYA            # say it returns {"nonce": 2}
TX=$(cargo run -q -- sign maya noah 5 2)               # amount 5, nonce 2, fee 0
curl -X POST --data "$TX" http://127.0.0.1:8080/api/tx
```

## Run several nodes

The third argument is a comma-separated list of peers. Run each command in its own terminal, from `proxy/`:

```bash
cargo run -- 127.0.0.1:8080 ../data   http://127.0.0.1:8081
cargo run -- 127.0.0.1:8081 /tmp/b    http://127.0.0.1:8080
```

Mine on either website and the other follows within a few seconds. Payments spread the same way. Nodes pass things along, so peers don't all have to know each other: in a line A ↔ B ↔ C, a block mined on A still reaches C.

## The rules

- **Accounts** are public keys. Balances come from replaying every block from the start.
- **Payments** are signed with Ed25519. Each one has a nonce (0, 1, 2, … per sender) so it can't be sent twice.
- **Fees:** the sender pays `amount + fee`, and the miner of the block gets the fee.
- **Blocks** hold up to 100 payments. A block is valid when its SHA-256 hash starts with enough zero bits.
- **Difficulty** starts at 16 bits. Every 10 blocks it compares how long those blocks took with a 10-second target. Much too fast adds a bit (twice the work). Much too slow removes one, never below 16.
- **The reward** is 50 coins, halving every 100 blocks: 50, 25, 12, 6, 3, 1, then 0. Total supply is capped at 9,700 coins.
- **Forks:** when two nodes disagree, the chain with more total proof of work wins. Payments from the losing blocks go back into the pending list.

## Tests and docs

```bash
cargo test
cd proxy && cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo doc --document-private-items --open
```

The library has integration tests in `tests/flow.rs` and a few doc tests. The website has unit tests for form parsing, URL encoding, and password hashing.

## Known limits

- The server holds every private key in `data/wallets.json`, like an exchange. Whoever runs the node can spend from any wallet. A public node should sign in the browser instead.
- Passwords use repeated SHA-256. A real site would use a hash made for passwords, like argon2 or bcrypt.
- No HTTPS, so passwords and cookies cross the network in plain text. Only run it on your own computer or a network you trust.
- Anyone can call `/api/announce` and make a node fetch from any address.
- A node keeps its lock while downloading from a peer. A 10-second timeout stops two nodes from waiting on each other forever.

## AI use

Parts of this project were written with help from Cursor (an AI coding assistant): scaffolding, networking, the website, sign-in, and this README. I reviewed and can explain the code, and the design choices (proof of work, fees, sync, custodial sign-in) are intentional for the StuCo project.
