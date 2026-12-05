//! The other nodes this one talks to, and how it tells them about new things.
//!
//! New block: we POST `{"peer": <our url>}` to their `/api/announce`, and they
//! run `sync` against us. They only change anything if our chain has more work.
//! New payment: we POST it to their `/api/tx`. They pass it on only if they did
//! not already have it, so a payment stops spreading once every node has it.
//!
//! Each message goes out on its own thread so a slow or dead peer cannot hold up
//! the page that mined the block.

use std::sync::OnceLock;
use std::thread;

use serde_json::json;

struct Peers {
    me: String,
    list: Vec<String>,
}

static PEERS: OnceLock<Peers> = OnceLock::new();

/// `list` is comma separated, like `http://127.0.0.1:8081,http://127.0.0.1:8082`.
pub fn init(me: String, list: &str) {
    let list = list
        .split(',')
        .map(|peer| peer.trim().trim_end_matches('/').to_string())
        .filter(|peer| !peer.is_empty())
        .collect();
    let _ = PEERS.set(Peers { me, list });
}

pub fn list() -> &'static [String] {
    PEERS
        .get()
        .map(|peers| peers.list.as_slice())
        .unwrap_or(&[])
}

/// Tell every peer we have a new block.
pub fn announce_block() {
    let Some(peers) = PEERS.get() else { return };
    let body = json!({ "peer": peers.me }).to_string();
    send_to_all("/api/announce", body);
}

/// Pass a payment we just accepted on to every peer.
pub fn forward_tx(tx_json: String) {
    send_to_all("/api/tx", tx_json);
}

fn send_to_all(path: &'static str, body: String) {
    for peer in list() {
        let body = body.clone();
        thread::spawn(move || {
            if let Err(err) = coin::sync::post(peer, path, &body) {
                eprintln!("peer {peer} {path}: {err}");
            }
        });
    }
}
