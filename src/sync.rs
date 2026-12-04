//! Catch up with another node by downloading its blocks over the JSON API.
//!
//! Every block goes through `Ledger::append`, the same checks as a block mined
//! here, so a peer cannot slip in a fake one. Forks are not handled yet: if the
//! peer's chain disagrees with ours, sync stops with an error.

use std::io::{Read, Write};
use std::net::TcpStream;

use serde_json::Value;

use crate::ledger::Block;
use crate::node::Node;

/// Download every block the peer has that we do not. Returns how many were added.
pub fn sync(node: &mut Node, peer: &str) -> Result<usize, String> {
    let tip = get(peer, "/api/tip")?;
    let Some(peer_height) = tip["height"].as_u64() else {
        return Ok(0);
    };
    let mut added = 0;
    for height in node.ledger.next_height()..=peer_height {
        let reply = get(peer, &format!("/api/block/{height}"))?;
        let block: Block = serde_json::from_value(reply["block"].clone())
            .map_err(|err| format!("peer sent a bad block {height}: {err}"))?;
        node.ledger
            .append(block)
            .map_err(|err| format!("rejected block {height} from peer: {err}"))?;
        added += 1;
    }
    node.mempool.reconcile(node.ledger.state())?;
    Ok(added)
}

/// A tiny HTTP GET. `peer` looks like `http://127.0.0.1:8080`.
fn get(peer: &str, path: &str) -> Result<Value, String> {
    let host = peer.strip_prefix("http://").ok_or("peer must start with http://")?;
    let host = host.trim_end_matches('/');
    let mut stream = TcpStream::connect(host).map_err(|err| format!("cannot reach {peer}: {err}"))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
        .map_err(|err| err.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|err| err.to_string())?;
    let (head, body) = reply.split_once("\r\n\r\n").ok_or("peer sent a broken reply")?;
    if !head.starts_with("HTTP/1.1 200") {
        return Err(format!("peer said {}: {}", head.lines().next().unwrap_or(""), body.trim()));
    }
    serde_json::from_str(body).map_err(|err| format!("peer sent bad json: {err}"))
}
