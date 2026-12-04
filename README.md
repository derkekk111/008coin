cargo run -- new alice
cargo run -- new bob
cargo run -- mine alice
cargo run -- balance alice          # 50
cargo run -- send alice bob 10
cargo run -- balance alice          # still 50; the payment is only in the mempool
cargo run -- mine alice
cargo run -- balance bob            # 10
cargo run -- balance alice          # 90
cargo run -- chain

The `data/` directory is a small made-up chain: a few people have already mined and paid each other. Those keys are fake and only exist so the site is not empty.

```bash
cd proxy && cargo run
```

Then open http://127.0.0.1:8080/wallets. Stop the site before using the CLI on the same `data/` directory.