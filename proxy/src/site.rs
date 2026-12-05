//! The 008 coin pages: home, sign in, wallets, pending payments, chain.
//! Pages are GET; actions are POSTed forms that redirect back with a message.
//! Sending and mining need a signed-in user, and always use that user's wallet.

use std::fmt::Write as _;
use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;

use coin::node::{self, Node};

use crate::{accounts, esc, peers, respond, Request};

const MAX_BODY: u64 = 16 * 1024;

pub fn serve(
    client: TcpStream,
    reader: BufReader<TcpStream>,
    req: &Request,
    node: &Mutex<Node>,
) -> io::Result<()> {
    let (path, query) = req.target.split_once('?').unwrap_or((&req.target, ""));
    let user = signed_in(req);
    let user = user.as_deref();
    match (req.method.as_str(), path) {
        ("GET", "/") => {
            let html = home_page(&node::lock(node), user);
            respond(client, "200 OK", "text/html; charset=utf-8", &html)
        }
        ("GET", "/signin") => {
            let body = signin_page(user, &parse_form(query));
            page(
                client,
                "Sign in",
                "/signin",
                user,
                "Your password unlocks your wallet on this node",
                &body,
            )
        }
        ("GET", "/wallets") => {
            let node = node::lock(node);
            let body = wallets_page(&node, user, &parse_form(query));
            let subtitle = format!(
                "{} blocks &middot; {} pending",
                node.ledger.blocks().len(),
                node.mempool.len()
            );
            page(client, "Wallets", "/wallets", user, &subtitle, &body)
        }
        ("GET", "/pending") => {
            let node = node::lock(node);
            let body = pending_page(&node);
            page(
                client,
                "Pending",
                "/pending",
                user,
                "Payments waiting for the next block",
                &body,
            )
        }
        ("GET", "/chain") => {
            let node = node::lock(node);
            let body = chain_page(&node);
            let subtitle = format!(
                "{} blocks &middot; next block needs {} zero bits",
                node.ledger.blocks().len(),
                node.ledger.next_bits()
            );
            page(client, "Chain", "/chain", user, &subtitle, &body)
        }
        ("POST", "/signin" | "/signup" | "/signout" | "/send" | "/mine") => {
            if !same_origin(req) {
                return respond(
                    client,
                    "403 Forbidden",
                    "text/plain",
                    "cross-origin form post refused\n",
                );
            }
            let form = match read_body(reader, req) {
                Ok(body) => parse_form(&body),
                Err(err) => return redirect(client, &format!("/wallets?err={}", encode(&err)), ""),
            };
            match path {
                "/signin" | "/signup" => match sign_in(node, path == "/signup", &form) {
                    Ok((token, msg)) => {
                        let cookie = format!(
                            "Set-Cookie: session={token}; Path=/; HttpOnly; SameSite=Lax\r\n"
                        );
                        redirect(client, &format!("/wallets?msg={}", encode(&msg)), &cookie)
                    }
                    Err(err) => redirect(client, &format!("/signin?err={}", encode(&err)), ""),
                },
                "/signout" => {
                    if let Some(token) = session_token(req) {
                        accounts::end_session(token);
                    }
                    redirect(client, "/", "Set-Cookie: session=; Path=/; Max-Age=0\r\n")
                }
                _ => {
                    let Some(user) = user else {
                        return redirect(client, "/signin?err=sign%20in%20first", "");
                    };
                    let result = if path == "/send" {
                        send(node, user, &form)
                    } else {
                        mine(node, user)
                    };
                    let location = match result {
                        Ok(msg) => format!("/wallets?msg={}", encode(&msg)),
                        Err(err) => format!("/wallets?err={}", encode(&err)),
                    };
                    redirect(client, &location, "")
                }
            }
        }
        (
            _,
            "/wallets" | "/pending" | "/chain" | "/signin" | "/signup" | "/signout" | "/send"
            | "/mine",
        ) => respond(
            client,
            "405 Method Not Allowed",
            "text/plain",
            "method not allowed\n",
        ),
        _ => respond(client, "404 Not Found", "text/plain", "not found\n"),
    }
}

/// The `session` cookie the browser sent, if any.
fn session_token(req: &Request) -> Option<&str> {
    header(req, "cookie")?
        .split(';')
        .find_map(|pair| pair.trim().strip_prefix("session="))
        .filter(|token| !token.is_empty())
}

/// The wallet name this browser is signed in as.
pub fn signed_in(req: &Request) -> Option<String> {
    accounts::user(session_token(req)?)
}

/// Sign in, or (for `/signup`) make an account first. Returns a new session token.
fn sign_in(
    node: &Mutex<Node>,
    signup: bool,
    form: &[(String, String)],
) -> Result<(String, String), String> {
    let name = field(form, "name")?;
    let password = field(form, "password")?;
    let msg = if signup {
        accounts::check_new_password(password)?;
        if accounts::has_password(name) {
            return Err(format!("{name} already has an account; sign in instead"));
        }
        let claimed = node::lock(node).wallets.get(name).is_ok();
        if !claimed {
            node::lock(node)
                .wallets
                .create(name)
                .map_err(|err| err.to_string())?;
        }
        accounts::set_password(name, password)?;
        if claimed {
            format!("welcome, {name}! that wallet had no password yet, so it is yours now")
        } else {
            format!("welcome, {name}! your new wallet is ready")
        }
    } else {
        if !accounts::check(name, password) {
            return Err("wrong name or password".into());
        }
        format!("signed in as {name}")
    };
    Ok((accounts::start_session(name), msg))
}

fn send(node: &Mutex<Node>, from: &str, form: &[(String, String)]) -> Result<String, String> {
    let to = match field(form, "to")? {
        "other" => field(form, "to_addr")?,
        to => to,
    };
    let amount: u64 = field(form, "amount")?
        .parse()
        .map_err(|_| "amount must be a positive integer")?;
    let fee: u64 = match field(form, "fee") {
        Ok(text) => text.parse().map_err(|_| "fee must be a number")?,
        Err(_) => 0,
    };
    let tx = node::lock(node)
        .send(from, to, amount, fee)
        .map_err(|err| err.to_string())?;
    peers::forward_tx(serde_json::to_string(&tx).map_err(|err| err.to_string())?);
    Ok(format!(
        "sent {amount} (fee {fee}) from {from} to {to}; txid {} is pending until the next block is mined",
        tx.id()
    ))
}

fn mine(node: &Mutex<Node>, name: &str) -> Result<String, String> {
    let (hash, height) = node::mine_shared(node, name).map_err(|err| err.to_string())?;
    let paid = node::lock(node).ledger.blocks()[height as usize].txs[0].amount;
    peers::announce_block();
    Ok(format!(
        "mined block {height} ({hash}); {paid} coins to {name}"
    ))
}

/// The look of stuco.rs: navy background, peach headings and links, thin row lines.
const STYLE: &str = r#"
:root { --bg: #051726; --text: #d1d5db; --primary: #fdba74; --secondary: #fb923c; --tertiary: #4b5563; }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--text); line-height: 1.625;
  font-family: ui-sans-serif, system-ui, sans-serif, "Apple Color Emoji", "Segoe UI Emoji"; }
a { color: var(--primary); text-decoration: none; }
a:hover { color: var(--secondary); }
code, .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.85em; }
.nav { position: sticky; top: 0; z-index: 50; display: flex; align-items: center; justify-content: space-between;
  padding: 16px 24px; background: var(--bg); }
.brand { display: flex; align-items: center; gap: 12px; font-size: 18px; font-weight: 900; letter-spacing: 0.05em; }
.links { display: flex; gap: 24px; font-weight: 600; }
.links { align-items: center; }
.links a.active { color: var(--secondary); }
.links form { margin: 0; }
.links button { margin: 0; padding: 4px 12px; background: none; color: var(--primary); border: 1px solid var(--tertiary); }
.links button:hover { background: none; color: var(--secondary); border-color: var(--secondary); }
.me { color: var(--text); font-weight: 400; }
.me b { color: var(--primary); }
.cta { display: inline-block; margin-top: 16px; padding: 8px 18px; background: var(--primary); color: var(--bg);
  border-radius: 4px; font-weight: 700; }
.cta:hover { background: var(--secondary); color: var(--bg); }
.wrap { max-width: 1024px; margin: 0 auto; padding: 0 32px; }
.title { text-align: center; padding: 56px 0 8px; }
.title h1 { margin: 0; color: var(--primary); font-size: 60px; line-height: 1; font-weight: 700; letter-spacing: 0.025em; }
.title p { margin: 16px 0 0; font-size: 24px; font-weight: 600; color: rgba(255,255,255,0.9); }
h2 { color: var(--primary); font-size: 24px; margin: 48px 0 12px; }
table { width: 100%; border-collapse: collapse; text-align: left; }
th { padding: 8px; font-weight: 700; border-bottom: 1px solid var(--tertiary); }
td { padding: 8px; vertical-align: top; border-bottom: 1px solid rgba(75,85,99,0.5); }
td.key { color: var(--secondary); white-space: nowrap; }
td.num { font-variant-numeric: tabular-nums; }
.muted { color: #9ca3af; }
.grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(280px, 1fr)); gap: 24px; align-items: start; }
.card { background: rgba(0,0,0,0.3); border: 1px solid rgba(75,85,99,0.5); border-radius: 4px; padding: 20px 24px; }
.card h2 { margin-top: 0; font-size: 20px; }
label { display: block; margin: 10px 0 4px; font-size: 14px; font-weight: 600; }
input, select { width: 100%; padding: 8px 10px; background: rgba(0,0,0,0.4); color: var(--text);
  border: 1px solid var(--tertiary); border-radius: 4px; font: inherit; }
input:focus, select:focus { outline: none; border-color: var(--primary); }
select { appearance: none; cursor: pointer; padding-right: 32px;
  background: rgba(0,0,0,0.4) url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='8'%3E%3Cpath d='M1 1l5 5 5-5' stroke='%23fdba74' stroke-width='2' fill='none'/%3E%3C/svg%3E") no-repeat right 12px center; }
select option, select optgroup { background: var(--bg); color: var(--text); }
.hidden { display: none; }
button { margin-top: 16px; padding: 8px 18px; background: var(--primary); color: var(--bg); border: 0;
  border-radius: 4px; font: inherit; font-weight: 700; cursor: pointer; }
button:hover { background: var(--secondary); }
.note { font-size: 14px; color: #9ca3af; margin: 12px 0 0; }
.banner { margin: 32px 0 0; padding: 12px 16px; border-radius: 4px; border-left: 4px solid; word-break: break-word; }
.banner.ok { background: rgba(34,197,94,0.1); border-color: #22c55e; }
.banner.err { background: rgba(239,68,68,0.1); border-color: #ef4444; }
.badge { display: inline-block; padding: 0 8px; border-radius: 4px; font-size: 12px; font-weight: 700;
  background: rgba(251,146,60,0.15); color: var(--secondary); }
.hero { display: flex; align-items: center; min-height: 50vh; margin-top: -64px; padding: 112px 48px 48px;
  background: radial-gradient(circle at 75% 40%, rgba(251,146,60,0.35), transparent 45%),
              radial-gradient(circle at 20% 80%, rgba(196,18,48,0.35), transparent 40%), #0b2236;
  box-shadow: 0 25px 50px -12px rgba(0,0,0,0.25); }
.hero-card { display: flex; gap: 40px; align-items: center; background: rgba(0,0,0,0.6); padding: 40px 48px;
  max-width: 820px; border-radius: 4px; backdrop-filter: blur(4px); }
.hero-card h1 { margin: 0; padding-bottom: 16px; border-bottom: 1px solid rgba(255,255,255,0.2);
  color: var(--primary); font-size: 60px; line-height: 1; letter-spacing: 0.025em; }
.hero-card p { margin: 16px 0 0; font-size: 24px; font-weight: 600; color: rgba(255,255,255,0.9); }
.lead { font-size: 20px; margin: 48px 0 24px; }
footer { padding: 32px 0; text-align: center; font-size: 12px; color: var(--tertiary); }
@media (max-width: 700px) {
  .links { gap: 14px; font-size: 14px; } .title h1, .hero-card h1 { font-size: 40px; }
  .hero { padding: 96px 16px 32px; } .hero-card { flex-direction: column; padding: 28px; }
}
"#;

/// The coin logo, drawn at any size.
pub fn logo(size: u32) -> String {
    format!(
        r##"<svg width="{size}" height="{size}" viewBox="0 0 200 200" role="img" aria-label="CMU Rust 008 coin">
<circle cx="100" cy="100" r="95" fill="#c41230"/>
<circle cx="100" cy="100" r="82" fill="none" stroke="#f74c00" stroke-width="6"/>
<circle cx="100" cy="100" r="72" fill="none" stroke="#fff" stroke-width="1.5" stroke-dasharray="3 4"/>
<text x="100" y="72" text-anchor="middle" font-family="Helvetica,Arial,sans-serif" font-size="17" font-weight="bold" fill="#fff">CMU RUST</text>
<text x="100" y="125" text-anchor="middle" font-family="Courier New,monospace" font-size="54" font-weight="bold" fill="#fff">008</text>
<text x="100" y="152" text-anchor="middle" font-family="Helvetica,Arial,sans-serif" font-size="17" font-weight="bold" fill="#f74c00">COIN</text>
</svg>"##
    )
}

/// Every page: the sticky top bar, the body, and the footer. `active` is the
/// path of the current page, so its link is highlighted.
pub fn layout(
    title: &str,
    active: &str,
    head_extra: &str,
    user: Option<&str>,
    body: &str,
) -> String {
    let mut links = String::new();
    for (href, name) in [
        ("/wallets", "Wallets"),
        ("/pending", "Pending"),
        ("/chain", "Chain"),
        ("/log", "Log"),
    ] {
        let class = if href == active { " class=active" } else { "" };
        let _ = write!(links, "<a href={href}{class}>{name}</a>");
    }
    match user {
        Some(name) => {
            let _ = write!(
                links,
                "<span class=me>Hi, <b>{}</b></span><form method=post action=/signout><button>Sign out</button></form>",
                esc(name)
            );
        }
        None => {
            let class = if active == "/signin" {
                " class=active"
            } else {
                ""
            };
            let _ = write!(links, "<a href=/signin{class}>Sign in</a>");
        }
    }
    format!(
        "<!doctype html><html><head><meta charset=utf-8>\
         <meta name=viewport content=\"width=device-width, initial-scale=1\">{head_extra}\
         <title>{title} | 008 coin</title><style>{STYLE}</style></head><body>\
         <div class=nav><a class=brand href=/>{}008 coin</a><div class=links>{links}</div></div>\
         {body}<footer>&copy; 2026 008 coin &middot; a CMU Rust StuCo (98-008) project</footer></body></html>",
        logo(32)
    )
}

fn page(
    client: TcpStream,
    title: &str,
    active: &str,
    user: Option<&str>,
    subtitle: &str,
    body: &str,
) -> io::Result<()> {
    let html = layout(
        title,
        active,
        "",
        user,
        &format!(
            "<div class=title><h1>{title}</h1><p>{subtitle}</p></div><div class=wrap>{body}</div>"
        ),
    );
    respond(client, "200 OK", "text/html; charset=utf-8", &html)
}

/// `7de6560627c2…e15079`, with the whole key on hover.
fn short(key: &str) -> String {
    if key.len() <= 20 {
        return format!("<code>{}</code>", esc(key));
    }
    format!(
        "<code title=\"{0}\">{1}&hellip;{2}</code>",
        esc(key),
        esc(&key[..10]),
        esc(&key[key.len() - 6..])
    )
}

/// A wallet name if we have one, otherwise the short key.
fn who(node: &Node, key: &str) -> String {
    let label = node.wallets.label(key);
    if label == key {
        short(key)
    } else {
        esc(&label)
    }
}

fn ago(time: u64) -> String {
    let secs = crate::now_secs().saturating_sub(time);
    match secs {
        0..=59 => format!("{secs}s ago"),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86399 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

fn supply(node: &Node) -> u64 {
    node.ledger.state().balances.values().sum()
}

pub fn home_page(node: &Node, user: Option<&str>) -> String {
    let height = match node.ledger.blocks().len() {
        0 => "none yet".to_string(),
        n => (n - 1).to_string(),
    };
    let tip = node
        .ledger
        .tip()
        .map(|hash| short(&hash))
        .unwrap_or_else(|| "&mdash;".into());
    let body = format!(
        "<div class=hero><div class=hero-card>{logo}<div><h1>008 coin</h1><p>CMU 98-008 &middot; a proof-of-work coin in Rust</p></div></div></div>\
         <div class=wrap><p class=lead>008 coin is a small cryptocurrency written from scratch for the CMU Rust StuCo. \
         It has signed payments, a mempool, proof-of-work mining that adjusts its difficulty, fees, a reward that halves, \
         and nodes that share blocks and agree on the chain with the most work. \
         <a href=/signin>Sign in</a> to send coins or mine a block, see everyone's balance on <a href=/wallets>wallets</a>, or read the code on \
         <a href=https://github.com/derkekk111/008coin>GitHub</a>.</p>\
         <table>\
         <tr><td class=key>Height</td><td>{height}</td></tr>\
         <tr><td class=key>Tip</td><td>{tip}</td></tr>\
         <tr><td class=key>Coins in circulation</td><td>{supply} of 9,700</td></tr>\
         <tr><td class=key>Next reward</td><td>{reward} coins plus fees</td></tr>\
         <tr><td class=key>Difficulty</td><td>{bits} zero bits</td></tr>\
         <tr><td class=key>Pending payments</td><td><a href=/pending>{pending}</a></td></tr>\
         <tr><td class=key>Peers</td><td>{peers}</td></tr>\
         <tr><td class=key>API</td><td><a href=/api/tip><code>/api/tip</code></a>, <code>/api/block/&lt;height&gt;</code>, \
         <code>/api/balance/&lt;address&gt;</code>, <code>POST /api/tx</code></td></tr>\
         </table></div>",
        logo = logo(150),
        supply = supply(node),
        reward = coin::reward_at(node.ledger.next_height()),
        bits = node.ledger.next_bits(),
        pending = node.mempool.len(),
        peers = peers::list().len(),
    );
    layout("Home", "/", "", user, &body)
}

fn wallets_page(node: &Node, user: Option<&str>, query: &[(String, String)]) -> String {
    let mut html = String::new();
    if let Ok(msg) = field(query, "msg") {
        let _ = write!(html, "<div class=\"banner ok\">{}</div>", esc(msg));
    }
    if let Ok(err) = field(query, "err") {
        let _ = write!(html, "<div class=\"banner err\">Error: {}</div>", esc(err));
    }
    let others: Vec<_> = node
        .ledger
        .state()
        .balances
        .iter()
        .filter(|(key, _)| node.wallets.iter().all(|w| &w.public != *key))
        .collect();

    match user.and_then(|name| node.wallets.get(name).ok()) {
        Some(me) => {
            let pending = node.pending_state().unwrap_or_else(|_| node.ledger.state().clone());
            let _ = write!(
                html,
                "<h2>Your wallet</h2><table>\
                 <tr><td class=key>Name</td><td>{}</td></tr>\
                 <tr><td class=key>Balance</td><td>{} coins</td></tr>\
                 <tr><td class=key>After pending</td><td class=muted>{} coins</td></tr>\
                 <tr><td class=key>Address</td><td><code>{}</code></td></tr></table>",
                esc(&me.name),
                node.ledger.balance(&me.public),
                pending.balances.get(&me.public).copied().unwrap_or(0),
                esc(&me.public)
            );
            html.push_str(&action_cards(node, &me.name, &others));
        }
        None => html.push_str(
            "<div class=card style=\"margin-top:32px\"><h2>Sign in to use your wallet</h2>\
             <p class=muted style=\"margin:0\">Anyone can look at balances. To send coins or mine a block, sign in, \
             or create an account to get a new wallet.</p>\
             <a class=cta href=/signin>Sign in or create an account</a></div>",
        ),
    }

    html.push_str("<h2>Everyone</h2><table><tr><th>Name</th><th>Balance</th><th>Address</th></tr>");
    for wallet in node.wallets.iter() {
        let you = if user == Some(wallet.name.as_str()) {
            " <span class=badge>you</span>"
        } else {
            ""
        };
        let _ = write!(
            html,
            "<tr><td class=key>{}{you}</td><td class=num>{}</td><td>{}</td></tr>",
            esc(&wallet.name),
            node.ledger.balance(&wallet.public),
            short(&wallet.public)
        );
    }
    for (key, balance) in &others {
        let _ = write!(
            html,
            "<tr><td class=muted>not on this node</td><td class=num>{balance}</td><td>{}</td></tr>",
            short(key)
        );
    }
    html.push_str("</table>");
    html
}

/// The Send and Mine forms for the signed-in wallet `me`.
fn action_cards(node: &Node, me: &str, others: &[(&String, &u64)]) -> String {
    let mut to_options = String::from(
        "<option value=\"\" disabled selected>Choose who gets it</option><optgroup label=\"Wallets on this node\">",
    );
    for wallet in node.wallets.iter().filter(|w| w.name != me) {
        let name = esc(&wallet.name);
        let balance = node.ledger.balance(&wallet.public);
        let _ = write!(
            to_options,
            "<option value=\"{name}\">{name} &middot; {balance} coins</option>"
        );
    }
    to_options.push_str("</optgroup>");
    if !others.is_empty() {
        to_options.push_str("<optgroup label=\"Other accounts\">");
        for (key, balance) in others {
            let key = esc(key);
            let _ = write!(
                to_options,
                "<option value=\"{key}\">{}&hellip;{} &middot; {balance} coins</option>",
                &key[..10],
                &key[key.len() - 6..]
            );
        }
        to_options.push_str("</optgroup>");
    }
    to_options.push_str("<option value=other>Paste an address&hellip;</option>");
    format!(
        "<div class=grid style=\"margin-top:48px\">\
         <form class=card method=post action=/send><h2>Send coins</h2>\
         <label>To</label><select name=to required onchange=\"var a=this.form.to_addr; a.classList.toggle('hidden', this.value!='other'); a.required=this.value=='other'\">{to_options}</select>\
         <input name=to_addr class=hidden placeholder=\"64-character address\" style=\"margin-top:8px\">\
         <label>Amount</label><input name=amount type=number min=1 required>\
         <label>Fee</label><input name=fee type=number min=0 value=0>\
         <button>Send</button>\
         <p class=note>Waits in <a href=/pending>pending</a> until a block is mined. Miners take the highest fees first.</p></form>\
         <form class=card method=post action=/mine onsubmit=\"this.querySelector('button').textContent='Mining\u{2026}'\">\
         <h2>Mine a block</h2>\
         <p class=muted style=\"margin:0\">The reward goes to you, <b>{me}</b>.</p>\
         <button>Mine</button>\
         <p class=note>Confirms pending payments and pays {reward} new coins plus their fees. \
         Needs a hash starting with {bits} zero bits, so it can take a moment.</p></form>\
         </div>",
        me = esc(me),
        reward = coin::reward_at(node.ledger.next_height()),
        bits = node.ledger.next_bits(),
    )
}

fn signin_page(user: Option<&str>, query: &[(String, String)]) -> String {
    let mut html = String::new();
    if let Ok(err) = field(query, "err") {
        let _ = write!(html, "<div class=\"banner err\">Error: {}</div>", esc(err));
    }
    if let Some(name) = user {
        let _ = write!(
            html,
            "<p style=\"text-align:center;margin-top:32px\">You are signed in as <b>{}</b>. Go to <a href=/wallets>your wallet</a>.</p>",
            esc(name)
        );
        return html;
    }
    html.push_str(
        "<div class=grid style=\"margin-top:32px\">\
         <form class=card method=post action=/signin><h2>Sign in</h2>\
         <label>Name</label><input name=name autocomplete=username required>\
         <label>Password</label><input name=password type=password autocomplete=current-password required>\
         <button>Sign in</button></form>\
         <form class=card method=post action=/signup><h2>Create an account</h2>\
         <label>Name</label><input name=name pattern=\"[A-Za-z0-9_-]{1,32}\" placeholder=\"letters, digits, - or _\" autocomplete=username required>\
         <label>Password</label><input name=password type=password minlength=8 placeholder=\"at least 8 characters\" autocomplete=new-password required>\
         <button>Create account</button>\
         <p class=note>Makes you a new wallet with its own key pair. The node keeps the private key, and your \
         password decides who may use it. If the name is a demo wallet nobody has claimed yet, you get that wallet.</p></form>\
         </div>",
    );
    html
}

fn pending_page(node: &Node) -> String {
    if node.mempool.is_empty() {
        return "<p class=muted style=\"text-align:center\">No payments waiting. Send one from <a href=/wallets>wallets</a>.</p>".into();
    }
    let mut html = String::from("<table><tr><th>From</th><th>To</th><th>Amount</th><th>Fee</th><th>Nonce</th><th>Txid</th></tr>");
    for tx in node.mempool.iter() {
        let _ = write!(
            html,
            "<tr><td class=key>{}</td><td>{}</td><td class=num>{}</td><td class=num>{}</td><td class=\"num muted\">{}</td><td>{}</td></tr>",
            who(node, &tx.from),
            who(node, &tx.to),
            tx.amount,
            tx.fee,
            tx.nonce,
            short(&tx.id())
        );
    }
    html.push_str("</table>");
    html
}

fn chain_page(node: &Node) -> String {
    let blocks = node.ledger.blocks();
    if blocks.is_empty() {
        return "<p class=muted style=\"text-align:center\">No blocks yet. Mine one from <a href=/wallets>wallets</a>.</p>".into();
    }
    let mut html = String::from(
        "<table><tr><th>Height</th><th>Hash</th><th>Mined</th><th>Transactions</th></tr>",
    );
    for (height, block) in blocks.iter().enumerate().rev() {
        let mut txs = String::new();
        for tx in &block.txs {
            if tx.from == "coinbase" {
                let _ = write!(
                    txs,
                    "<span class=badge>reward</span> {} gets {}<br>",
                    who(node, &tx.to),
                    tx.amount
                );
            } else {
                let fee = if tx.fee > 0 {
                    format!(" <span class=muted>(fee {})</span>", tx.fee)
                } else {
                    String::new()
                };
                let _ = write!(
                    txs,
                    "{} &rarr; {}: {}{fee}<br>",
                    who(node, &tx.from),
                    who(node, &tx.to),
                    tx.amount
                );
            }
        }
        let _ = write!(
            html,
            "<tr><td class=key>{height}</td><td>{}</td><td class=muted title=\"unix time {}, nonce {}\">{}</td><td>{txs}</td></tr>",
            short(&coin::ledger::block_hash(block)),
            block.header.time,
            block.header.nonce,
            ago(block.header.time)
        );
    }
    html.push_str("</table>");
    html
}

/// `extra` is more header lines, like a `Set-Cookie`, each ending in `\r\n`.
fn redirect(mut client: TcpStream, location: &str, extra: &str) -> io::Result<()> {
    write!(
        client,
        "HTTP/1.1 303 See Other\r\nLocation: {location}\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n"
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
    let len: u64 = header(req, "content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if len > MAX_BODY {
        return Err("form too large".into());
    }
    let mut body = Vec::new();
    reader
        .take(len)
        .read_to_end(&mut body)
        .map_err(|err| err.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_form_decodes_plus_and_percent() {
        let form = parse_form("a=1&b=x+y%21&empty=");
        assert_eq!(
            form,
            vec![
                ("a".into(), "1".into()),
                ("b".into(), "x y!".into()),
                ("empty".into(), "".into()),
            ]
        );
    }

    #[test]
    fn encode_round_trips_through_decode() {
        let original = "hello world! & %";
        assert_eq!(decode(&encode(original)), original);
    }

    #[test]
    fn field_trims_and_rejects_missing() {
        let form = vec![("name".into(), "  maya  ".into())];
        assert_eq!(field(&form, "name").unwrap(), "maya");
        assert!(field(&form, "password").unwrap_err().contains("missing"));
    }

    #[test]
    fn short_key_is_shown_in_full() {
        assert_eq!(short("abc"), "<code>abc</code>");
        let long = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let html = short(long);
        assert!(html.contains("0123456789"));
        assert!(html.contains("abcdef"));
        assert!(html.contains("title="));
    }
}
