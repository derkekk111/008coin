//! Catch up with another node by downloading its blocks over the JSON API.
//!
//! Every block is checked with the same rules as a block mined here, so a peer
//! cannot slip in a fake one.
//!
//! If the two chains disagree, the one with more total proof of work wins.
//! Payments from our blocks that lost go back into the mempool so they can be
//! mined again.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::Value;

use crate::ledger::{block_hash, Block};
use crate::node::Node;

/// What changed after catching up with a peer.
pub struct Synced {
    /// Blocks taken from the peer.
    pub added: usize,
    /// Our own blocks that were thrown away because the peer's chain was longer.
    pub dropped: usize,
}

/// Download blocks from `peer` and keep the chain with more work.
pub fn sync(node: &mut Node, peer: &str) -> crate::Result<Synced> {
    let nothing = Synced {
        added: 0,
        dropped: 0,
    };
    let tip = get(peer, "/api/tip")?;
    let Some(peer_height) = tip["height"].as_u64() else {
        return Ok(nothing);
    };
    let peer_work = tip["work"]
        .as_u64()
        .ok_or_else(|| crate::Error::from("peer did not say how much work it has"))?;
    if peer_work <= node.ledger.work() {
        // On a tie we keep our chain: whoever we heard from first wins.
        return Ok(nothing);
    }
    let peer_len = peer_height as usize + 1;
    let our_len = node.ledger.blocks().len();

    // Walk back until our block at `fork - 1` is the same as the peer's.
    let mut fork = our_len.min(peer_len);
    while fork > 0 && peer_hash(peer, fork - 1)? != block_hash(&node.ledger.blocks()[fork - 1]) {
        fork -= 1;
    }

    let mut theirs = Vec::new();
    for height in fork..peer_len {
        theirs.push(peer_block(peer, height)?);
    }
    let added = theirs.len();

    if fork == our_len {
        for block in theirs {
            node.ledger.append(block)?;
        }
        node.mempool.reconcile(node.ledger.state())?;
        return Ok(Synced { added, dropped: 0 });
    }

    let ours = node.ledger.blocks().to_vec();
    let mut chain = ours[..fork].to_vec();
    chain.extend(theirs);
    node.ledger
        .replace(chain)
        .map_err(|err| crate::Error::from(format!("peer's chain was refused: {err}")))?;
    node.mempool.reconcile(node.ledger.state())?;

    // Rewards in the dropped blocks are gone; ordinary payments get another chance.
    for block in &ours[fork..] {
        for tx in block.txs.iter().skip(1) {
            let _ = node.mempool.add(tx.clone(), node.ledger.state());
        }
    }
    Ok(Synced {
        added,
        dropped: our_len - fork,
    })
}

fn peer_block(peer: &str, height: usize) -> crate::Result<Block> {
    let reply = get(peer, &format!("/api/block/{height}"))?;
    serde_json::from_value(reply["block"].clone())
        .map_err(|err| crate::Error::from(format!("peer sent a bad block {height}: {err}")))
}

fn peer_hash(peer: &str, height: usize) -> crate::Result<String> {
    let reply = get(peer, &format!("/api/block/{height}"))?;
    reply["hash"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| crate::Error::from(format!("peer sent no hash for block {height}")))
}

fn get(peer: &str, path: &str) -> crate::Result<Value> {
    request(peer, "GET", path, "")
}

/// Send JSON to a peer, e.g. a payment to `/api/tx`.
pub fn post(peer: &str, path: &str, body: &str) -> crate::Result<Value> {
    request(peer, "POST", path, body)
}

/// A tiny HTTP request. `peer` looks like `http://127.0.0.1:8080`.
fn request(peer: &str, method: &str, path: &str, body: &str) -> crate::Result<Value> {
    let host = peer
        .strip_prefix("http://")
        .ok_or_else(|| crate::Error::from("peer must start with http://"))?;
    let host = host.trim_end_matches('/');
    let mut stream = TcpStream::connect(host)
        .map_err(|err| crate::Error::from(format!("cannot reach {peer}: {err}")))?;
    // Two nodes that sync from each other at the same moment would otherwise wait forever.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(|err| crate::Error::from(err.to_string()))?;
    let mut reply = String::new();
    stream
        .read_to_string(&mut reply)
        .map_err(|err| crate::Error::from(err.to_string()))?;
    let (head, body) = reply
        .split_once("\r\n\r\n")
        .ok_or_else(|| crate::Error::from("peer sent a broken reply"))?;
    if !head.starts_with("HTTP/1.1 200") {
        return Err(crate::Error::from(format!(
            "peer said {}: {}",
            head.lines().next().unwrap_or(""),
            body.trim()
        )));
    }
    serde_json::from_str(body)
        .map_err(|err| crate::Error::from(format!("peer sent bad json: {err}")))
}
