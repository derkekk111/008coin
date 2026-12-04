//! A JSON API for programs instead of people. The server never sees a private key:
//! payments arrive already signed, and the node only checks them.
//!
//!   GET  /api/tip                 height and hash of the newest block
//!   GET  /api/balance/<address>   confirmed balance
//!   GET  /api/nonce/<address>     nonce to put in the next payment
//!   GET  /api/block/<height>      one block
//!   GET  /api/mempool             payments waiting to be mined
//!   POST /api/tx                  a signed payment as JSON, from `coin sign`

use std::io::{self, BufReader};
use std::net::TcpStream;
use std::sync::Mutex;

use coin::node::{self, Node};
use coin::tx::Tx;
use serde_json::{json, Value};

use crate::site::read_body;
use crate::{respond, Request};

pub fn serve(client: TcpStream, reader: BufReader<TcpStream>, req: &Request, node: &Mutex<Node>) -> io::Result<()> {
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
            .map(|nonce| json!({ "address": address, "nonce": nonce })),
        ("GET", ["block", height]) => block(&node::lock(node), height),
        ("GET", ["mempool"]) => Ok(json!(node::lock(node).mempool.iter().collect::<Vec<_>>())),
        ("POST", ["tx"]) => submit(node, read_body(reader, req)),
        _ => return send(client, "404 Not Found", &json!({ "error": "no such api route" })),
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
    })
}

fn block(node: &Node, height: &str) -> Result<Value, String> {
    let height: usize = height.parse().map_err(|_| "height must be a number")?;
    let block = node.ledger.blocks().get(height).ok_or("no block at that height")?;
    Ok(json!({
        "height": height,
        "hash": coin::ledger::block_hash(block),
        "block": block,
    }))
}

fn submit(node: &Mutex<Node>, body: Result<String, String>) -> Result<Value, String> {
    let tx: Tx = serde_json::from_str(&body?).map_err(|err| format!("bad payment json: {err}"))?;
    let txid = node::lock(node).submit(tx)?;
    Ok(json!({ "txid": txid, "status": "mempool" }))
}

fn send(client: TcpStream, status: &str, value: &Value) -> io::Result<()> {
    respond(client, status, "application/json", &(value.to_string() + "\n"))
}
