//! A JSON API for programs instead of people. The server never sees a private key:
//! payments arrive already signed, and the node only checks them.
//!
//!   GET  /api/tip                 height, hash, difficulty, and total work
//!   GET  /api/balance/<address>   confirmed balance
//!   GET  /api/nonce/<address>     nonce to put in the next payment
//!   GET  /api/block/<height>      one block
//!   GET  /api/mempool             payments waiting to be mined
//!   GET  /api/peers               the nodes this one talks to
//!   POST /api/tx                  a signed payment as JSON, from `coin sign`
//!   POST /api/announce            `{"peer": url}`: that node has a new block, go sync

use std::io::{self, BufReader};
use std::net::TcpStream;
use std::sync::Mutex;

use coin::node::{self, Node};
use coin::tx::Tx;
use serde_json::{json, Value};

use crate::site::read_body;
use crate::{peers, respond, Request};

pub fn serve(
    client: TcpStream,
    reader: BufReader<TcpStream>,
    req: &Request,
    node: &Mutex<Node>,
) -> io::Result<()> {
    let path = req.target.split('?').next().unwrap_or("");
    let parts: Vec<&str> = path.trim_start_matches("/api/").split('/').collect();
    let result = match (req.method.as_str(), parts.as_slice()) {
        ("GET", ["tip"]) => Ok(tip(&node::lock(node))),
        ("GET", ["balance", address]) => Ok(json!({
            "address": address,
            "balance": node::lock(node).ledger.balance(address),
        })),
        ("GET", ["nonce", address]) => node::lock(node)
            .next_nonce(address)
            .map(|nonce| json!({ "address": address, "nonce": nonce }))
            .map_err(|err| err.to_string()),
        ("GET", ["block", height]) => block(&node::lock(node), height),
        ("GET", ["mempool"]) => Ok(json!(node::lock(node).mempool.iter().collect::<Vec<_>>())),
        ("GET", ["peers"]) => Ok(json!(peers::list())),
        ("POST", ["tx"]) => read_body(reader, req).and_then(|body| submit(node, body)),
        ("POST", ["announce"]) => read_body(reader, req).and_then(|body| announce(node, &body)),
        _ => {
            return send(
                client,
                "404 Not Found",
                &json!({ "error": "no such api route" }),
            )
        }
    };
    match result {
        Ok(value) => send(client, "200 OK", &value),
        Err(err) => send(client, "400 Bad Request", &json!({ "error": err })),
    }
}

fn tip(node: &Node) -> Value {
    json!({
        "height": node.ledger.blocks().len().checked_sub(1),
        "hash": node.ledger.tip(),
        "next_bits": node.ledger.next_bits(),
        "work": node.ledger.work(),
    })
}

fn block(node: &Node, height: &str) -> Result<Value, String> {
    let height: usize = height.parse().map_err(|_| "height must be a number")?;
    let block = node
        .ledger
        .blocks()
        .get(height)
        .ok_or("no block at that height")?;
    Ok(json!({
        "height": height,
        "hash": coin::ledger::block_hash(block),
        "block": block,
    }))
}

fn submit(node: &Mutex<Node>, body: String) -> Result<Value, String> {
    let tx: Tx = serde_json::from_str(&body).map_err(|err| format!("bad payment json: {err}"))?;
    let txid = node::lock(node).submit(tx).map_err(|err| err.to_string())?;
    peers::forward_tx(body);
    Ok(json!({ "txid": txid, "status": "mempool" }))
}

/// The lock is held while we download from the peer, then let go before we
/// announce, so the peer can ask us for our blocks in return.
fn announce(node: &Mutex<Node>, body: &str) -> Result<Value, String> {
    let body: Value =
        serde_json::from_str(body).map_err(|err| format!("bad announce json: {err}"))?;
    let peer = body["peer"].as_str().ok_or("announce needs a peer url")?;
    let synced = coin::sync::sync(&mut node::lock(node), peer).map_err(|err| err.to_string())?;
    if synced.added > 0 {
        peers::announce_block();
    }
    Ok(json!({ "added": synced.added, "dropped": synced.dropped }))
}

fn send(client: TcpStream, status: &str, value: &Value) -> io::Result<()> {
    respond(
        client,
        status,
        "application/json",
        &(value.to_string() + "\n"),
    )
}
