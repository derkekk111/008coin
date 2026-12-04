//! The 008 coin pages: wallets and balances, send, mine, pending payments, chain.
//! Pages are GET; actions are POSTed forms that redirect back to /wallets with a message.

use std::fmt::Write as _;
use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;

use coin::node::{self, Node};

use crate::{esc, respond, Request};

const MAX_BODY: u64 = 16 * 1024;

pub fn serve(client: TcpStream, reader: BufReader<TcpStream>, req: &Request, node: &Mutex<Node>) -> io::Result<()> {
    let (path, query) = req.target.split_once('?').unwrap_or((&req.target, ""));
    match (req.method.as_str(), path) {
        ("GET", "/wallets") => {
            let body = wallets_page(&node::lock(node), &parse_form(query));
            page(client, "wallets", &body)
        }
        ("GET", "/pending") => {
            let body = pending_page(&node::lock(node));
            page(client, "pending", &body)
        }
        ("GET", "/chain") => {
            let body = chain_page(&node::lock(node));
            page(client, "chain", &body)
        }
        ("POST", "/new" | "/send" | "/mine") => {
            if !same_origin(req) {
                return respond(client, "403 Forbidden", "text/plain", "cross-origin form post refused\n");
            }
            let result = match read_body(reader, req) {
                Ok(body) => {
                    let form = parse_form(&body);
                    match path {
                        "/new" => new_wallet(node, &form),
                        "/send" => send(node, &form),
                        _ => mine(node, &form),
                    }
                }
                Err(err) => Err(err),
            };
            let location = match result {
                Ok(msg) => format!("/wallets?msg={}", encode(&msg)),
                Err(err) => format!("/wallets?err={}", encode(&err)),
            };
            redirect(client, &location)
        }
        (_, "/wallets" | "/pending" | "/chain" | "/new" | "/send" | "/mine") => {
            respond(client, "405 Method Not Allowed", "text/plain", "method not allowed\n")
        }
        _ => respond(client, "404 Not Found", "text/plain", "not found\n"),
    }
}

fn new_wallet(node: &Mutex<Node>, form: &[(String, String)]) -> Result<String, String> {
    let name = field(form, "name")?;
    let mut node = node::lock(node);
    let wallet = node.wallets.create(name)?;
    Ok(format!("created wallet {} with address {}", wallet.name, wallet.public))
}

fn send(node: &Mutex<Node>, form: &[(String, String)]) -> Result<String, String> {
    let from = field(form, "from")?;
    let to = field(form, "to")?;
    let amount: u64 = field(form, "amount")?
        .parse()
        .map_err(|_| "amount must be a positive integer")?;
    let txid = node::lock(node).send(from, to, amount)?;
    Ok(format!("sent {amount} from {from} to {to}; txid {txid} is pending until the next block is mined"))
}

fn mine(node: &Mutex<Node>, form: &[(String, String)]) -> Result<String, String> {
    let name = field(form, "name")?;
    let (hash, height) = node::mine_shared(node, name)?;
    Ok(format!("mined block {height} ({hash}); {} coins to {name}", coin::REWARD))
}

fn wallets_page(node: &Node, query: &[(String, String)]) -> String {
    let mut html = String::new();
    if let Ok(msg) = field(query, "msg") {
        let _ = write!(html, "<p style=\"color:green\">{}</p>", esc(msg));
    }
    if let Ok(err) = field(query, "err") {
        let _ = write!(html, "<p style=\"color:red\">error: {}</p>", esc(err));
    }
    let pending = node.pending_state().unwrap_or_else(|_| node.ledger.state().clone());
    let _ = write!(
        html,
        "<p>{} blocks, {} pending payments, {} coins per block mined.</p>",
        node.ledger.blocks().len(),
        node.mempool.len(),
        coin::REWARD
    );

    html.push_str("<h2>your wallets</h2>");
    if node.wallets.iter().next().is_none() {
        html.push_str("<p>no wallets yet; create one below.</p>");
    } else {
        html.push_str(
            "<table border=1 cellpadding=3><tr><th>name</th><th>balance</th>\
             <th>after pending</th><th>address (public key)</th></tr>",
        );
        for wallet in node.wallets.iter() {
            let _ = write!(
                html,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                esc(&wallet.name),
                node.ledger.balance(&wallet.public),
                pending.balances.get(&wallet.public).copied().unwrap_or(0),
                esc(&wallet.public)
            );
        }
        html.push_str("</table>");
    }

    let others: Vec<_> = node
        .ledger
        .state()
        .balances
        .iter()
        .filter(|(key, _)| node.wallets.iter().all(|w| &w.public != *key))
        .collect();
    if !others.is_empty() {
        html.push_str("<h2>other accounts</h2><table border=1 cellpadding=3><tr><th>address</th><th>balance</th></tr>");
        for (key, balance) in others {
            let _ = write!(html, "<tr><td><code>{}</code></td><td>{balance}</td></tr>", esc(key));
        }
        html.push_str("</table>");
    }

    let mut options = String::new();
    for wallet in node.wallets.iter() {
        let name = esc(&wallet.name);
        let _ = write!(options, "<option value=\"{name}\">{name}</option>");
    }
    let _ = write!(
        html,
        "<h2>send coins</h2>\
         <form method=post action=/send>\
         from <select name=from>{options}</select> \
         to <input name=to list=names placeholder=\"wallet name or address\" size=40 required> \
         amount <input name=amount type=number min=1 required> \
         <button>send</button></form>\
         <datalist id=names>{options}</datalist>\
         <p>Payments wait in <a href=/pending>pending</a> until someone mines a block.</p>\
         <h2>mine a block</h2>\
         <form method=post action=/mine>\
         reward goes to <select name=name>{options}</select> <button>mine</button></form>\
         <p>Confirms pending payments and pays {} coins. Takes a moment.</p>\
         <h2>new wallet</h2>\
         <form method=post action=/new>\
         name <input name=name pattern=\"[A-Za-z0-9_-]{{1,32}}\" required> <button>create</button></form>",
        coin::REWARD
    );
    html
}

fn pending_page(node: &Node) -> String {
    if node.mempool.is_empty() {
        return "<p>no pending payments.</p>".into();
    }
    let mut html = String::from(
        "<table border=1 cellpadding=3><tr><th>from</th><th>to</th><th>amount</th><th>nonce</th><th>txid</th></tr>",
    );
    for tx in node.mempool.iter() {
        let _ = write!(
            html,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
            esc(&node.wallets.label(&tx.from)),
            esc(&node.wallets.label(&tx.to)),
            tx.amount,
            tx.nonce,
            tx.id()
        );
    }
    html.push_str("</table>");
    html
}

fn chain_page(node: &Node) -> String {
    let blocks = node.ledger.blocks();
    if blocks.is_empty() {
        return "<p>no blocks yet; mine one from <a href=/wallets>wallets</a>.</p>".into();
    }
    let mut html = format!(
        "<p>{} blocks, tip <code>{}</code>. Newest first.</p>\
         <table border=1 cellpadding=3><tr><th>height</th><th>hash</th><th>time (UTC)</th>\
         <th>nonce</th><th>transactions</th></tr>",
        blocks.len(),
        node.ledger.tip().unwrap_or_default()
    );
    for (height, block) in blocks.iter().enumerate().rev() {
        let mut txs = String::new();
        for tx in &block.txs {
            let from = if tx.from == "coinbase" { "reward".to_string() } else { node.wallets.label(&tx.from) };
            let _ = write!(txs, "{} &rarr; {}: {}<br>", esc(&from), esc(&node.wallets.label(&tx.to)), tx.amount);
        }
        let t = block.header.time % 86400;
        let _ = write!(
            html,
            "<tr><td>{height}</td><td><code>{}</code></td><td>{:02}:{:02}:{:02}</td><td>{}</td><td>{txs}</td></tr>",
            coin::ledger::block_hash(block),
            t / 3600,
            t / 60 % 60,
            t % 60,
            block.header.nonce
        );
    }
    html.push_str("</table>");
    html
}

fn page(client: TcpStream, title: &str, body: &str) -> io::Result<()> {
    let html = format!(
        "<!doctype html><html><head><meta charset=utf-8><title>008 coin {title}</title></head><body>\
         <p><a href=/>home</a> | <a href=/wallets>wallets</a> | <a href=/pending>pending</a> | \
         <a href=/chain>chain</a> | <a href=/log>log</a></p><h1>{title}</h1>{body}</body></html>"
    );
    respond(client, "200 OK", "text/html; charset=utf-8", &html)
}

fn redirect(mut client: TcpStream, location: &str) -> io::Result<()> {
    write!(
        client,
        "HTTP/1.1 303 See Other\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

/// Browsers send Origin on form posts; refuse posts that some other site made the browser send.
fn same_origin(req: &Request) -> bool {
    match header(req, "origin") {
        None => true,
        Some(origin) => header(req, "host").is_some_and(|host| origin == format!("http://{host}")),
    }
}

pub fn read_body(reader: BufReader<TcpStream>, req: &Request) -> Result<String, String> {
    let len: u64 = header(req, "content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Err("form too large".into());
    }
    let mut body = Vec::new();
    reader.take(len).read_to_end(&mut body).map_err(|err| err.to_string())?;
    String::from_utf8(body).map_err(|_| "form is not utf-8".into())
}

fn header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn field<'a>(form: &'a [(String, String)], name: &str) -> Result<&'a str, String> {
    form.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("missing {name}"))
}

/// `a=1&b=x+y%21` -> [("a", "1"), ("b", "x y!")]
fn parse_form(text: &str) -> Vec<(String, String)> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(k), decode(v))
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push(hi << 4 | lo);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            byte => out.push(byte),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|d| d as u8)
}

fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
