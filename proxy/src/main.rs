//! A very basic HTTP forward proxy plus a tiny 008 coin site. std plus the coin crate in `..`.
//!
//! Run:   cd proxy && cargo run
//!        listens on 127.0.0.1:8080 and uses the CLI's ../data directory.
//!        cargo run -- 127.0.0.1:8099 /tmp/coin-data   picks another address and data directory;
//!        COIN_DATADIR=/tmp/coin-data cargo run also sets the data directory.
//!        cargo run -- 127.0.0.1:8081 /tmp/b http://127.0.0.1:8080   also names the peers
//!        to tell about new blocks and payments (comma separated; or COIN_PEERS=...).
//! Try:   curl -x http://127.0.0.1:8080 http://example.com/
//!        curl -x http://127.0.0.1:8080 https://example.com/     (tunnelled via CONNECT)
//! Site:  open http://127.0.0.1:8080/ in a browser (logo, links to the coin pages)
//!        /signin   sign in, or create an account (a wallet with a password)
//!        /wallets  balances; once signed in, send coins and mine a block
//!        /pending  payments waiting to be mined
//!        /chain    every block and its transactions
//! Log:   open http://127.0.0.1:8080/log (auto-refreshes, shows recent requests)
//!
//! The site keeps the node in memory. Stop it before using the `coin` CLI on the
//! same data directory, or the two will drift apart.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use coin::node::Node;

mod accounts;
mod api;
mod peers;
mod site;

const MAX_LOG: usize = 100;

struct Entry {
    when: u64,
    client: String,
    method: String,
    target: String,
    status: String,
    bytes: u64,
    millis: u128,
}

type Log = Arc<Mutex<VecDeque<Entry>>>;

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:8080".to_string());
    let datadir = std::env::args()
        .nth(2)
        .or_else(|| std::env::var("COIN_DATADIR").ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../data"));
    let node = match Node::open(&datadir) {
        Ok(node) => Arc::new(Mutex::new(node)),
        Err(e) => {
            eprintln!("error: cannot open coin data in {}: {e}", datadir.display());
            std::process::exit(1);
        }
    };
    if let Err(e) = accounts::init(&datadir) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
    let peer_list = std::env::args()
        .nth(3)
        .or_else(|| std::env::var("COIN_PEERS").ok())
        .unwrap_or_default();
    peers::init(format!("http://{addr}"), &peer_list);
    let listener = TcpListener::bind(&addr).expect("bind");
    println!(
        "proxy listening on http://{addr}  (site at http://{addr}/, log at http://{addr}/log)"
    );
    println!("coin data directory: {}", datadir.display());
    println!("peers: {:?}", peers::list());

    let log: Log = Arc::new(Mutex::new(VecDeque::new()));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let log = log.clone();
        let node = node.clone();
        thread::spawn(move || {
            if let Err(e) = handle(stream, &log, &node) {
                eprintln!("connection error: {e}");
            }
        });
    }
}

fn handle(client: TcpStream, log: &Log, node: &Mutex<Node>) -> io::Result<()> {
    let peer = client
        .peer_addr()
        .map(|a| a.to_string())
        .unwrap_or_default();
    let mut reader = BufReader::new(client.try_clone()?);
    let Some(req) = read_head(&mut reader)? else {
        return Ok(());
    };
    let start = Instant::now();

    let (status, bytes) = if req.method == "CONNECT" {
        tunnel(client, &req)?
    } else if req.target.starts_with("http://") {
        forward(client, reader, &req)?
    } else if req.target.starts_with('/') {
        match req.target.split('?').next().unwrap_or("/") {
            "/log" => serve_log(client, log, &req)?,
            path if path.starts_with("/api/") => api::serve(client, reader, &req, node)?,
            _ => site::serve(client, reader, &req, node)?,
        }
        return Ok(());
    } else {
        respond(
            client,
            "400 Bad Request",
            "text/plain",
            "bad request target\n",
        )?;
        ("400".to_string(), 0)
    };

    let entry = Entry {
        when: now_secs(),
        client: peer,
        method: req.method,
        target: req.target,
        status,
        bytes,
        millis: start.elapsed().as_millis(),
    };
    println!(
        "{} {} -> {} ({} bytes, {} ms)",
        entry.method, entry.target, entry.status, entry.bytes, entry.millis
    );
    let mut log = log.lock().unwrap();
    log.push_front(entry);
    log.truncate(MAX_LOG);
    Ok(())
}

fn read_head(reader: &mut BufReader<TcpStream>) -> io::Result<Option<Request>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Ok(None);
    };
    let (method, target) = (method.to_string(), target.to_string());

    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Ok(Some(Request {
        method,
        target,
        headers,
    }))
}

/// Plain HTTP: rewrite absolute-form target to origin-form, force `Connection: close`,
/// then stream the upstream response back until it closes.
fn forward(
    mut client: TcpStream,
    mut reader: BufReader<TcpStream>,
    req: &Request,
) -> io::Result<(String, u64)> {
    let rest = &req.target["http://".len()..];
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host_port = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };

    let mut upstream = match TcpStream::connect(&host_port) {
        Ok(s) => s,
        Err(e) => {
            respond(
                client,
                "502 Bad Gateway",
                "text/plain",
                &format!("upstream connect failed: {e}\n"),
            )?;
            return Ok(("502".to_string(), 0));
        }
    };

    let mut head = format!("{} {} HTTP/1.1\r\n", req.method, path);
    let mut content_length = 0u64;
    for (k, v) in &req.headers {
        let lk = k.to_ascii_lowercase();
        if matches!(
            lk.as_str(),
            "connection" | "proxy-connection" | "keep-alive"
        ) {
            continue;
        }
        if lk == "content-length" {
            content_length = v.parse().unwrap_or(0);
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    upstream.write_all(head.as_bytes())?;
    io::copy(&mut (&mut reader).take(content_length), &mut upstream)?;

    let mut buf = [0u8; 8192];
    let mut status = String::from("?");
    let mut total = 0u64;
    loop {
        let n = upstream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if total == 0 {
            // "HTTP/1.1 200 OK" -> "200"
            if let Some(code) = String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1) {
                status = code.to_string();
            }
        }
        client.write_all(&buf[..n])?;
        total += n as u64;
    }
    Ok((status, total))
}

/// HTTPS (or anything else): open a raw TCP tunnel and pump bytes both ways.
fn tunnel(mut client: TcpStream, req: &Request) -> io::Result<(String, u64)> {
    let upstream = match TcpStream::connect(&req.target) {
        Ok(s) => s,
        Err(e) => {
            respond(
                client,
                "502 Bad Gateway",
                "text/plain",
                &format!("upstream connect failed: {e}\n"),
            )?;
            return Ok(("502".to_string(), 0));
        }
    };
    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;

    let (mut c_read, mut u_write) = (client.try_clone()?, upstream.try_clone()?);
    let up = thread::spawn(move || {
        let n = io::copy(&mut c_read, &mut u_write).unwrap_or(0);
        let _ = u_write.shutdown(Shutdown::Write);
        n
    });
    let (mut u_read, mut c_write) = (upstream, client);
    let down = io::copy(&mut u_read, &mut c_write).unwrap_or(0);
    let _ = c_write.shutdown(Shutdown::Write);
    let up = up.join().unwrap_or(0);
    Ok(("tunnel".to_string(), up + down))
}

fn serve_log(client: TcpStream, log: &Log, req: &Request) -> io::Result<()> {
    let mut rows = String::new();
    for e in log.lock().unwrap().iter() {
        let t = e.when % 86400;
        rows.push_str(&format!(
            "<tr><td class=key>{:02}:{:02}:{:02}</td><td>{}</td><td>{}</td><td><code>{}</code></td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            t / 3600, t / 60 % 60, t % 60,
            esc(&e.client), esc(&e.method), esc(&e.target), esc(&e.status), e.bytes, e.millis
        ));
    }
    let body = format!(
        "<div class=title><h1>Log</h1><p>Recent requests &middot; refreshes every 2 seconds</p></div><div class=wrap>\
         <p class=muted>This server is also an HTTP proxy. Point a client at it, e.g. \
         <code>curl -x http://HOST:PORT http://example.com/</code>, and the request shows up here.</p>\
         <table><tr><th>Time (UTC)</th><th>Client</th><th>Method</th><th>Target</th><th>Status</th><th>Bytes</th><th>ms</th></tr>\n{rows}</table></div>"
    );
    let user = site::signed_in(req);
    let html = site::layout(
        "Log",
        "/log",
        "<meta http-equiv=refresh content=2>",
        user.as_deref(),
        &body,
    );
    respond(client, "200 OK", "text/html; charset=utf-8", &html)
}

fn respond(mut client: TcpStream, status: &str, ctype: &str, body: &str) -> io::Result<()> {
    write!(
        client,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
