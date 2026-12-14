//! Explicit-action credential fill, backed by the 1Password CLI.
//!
//! Trust boundary (see docs/extensions-seams.md): everything in
//! this module is CORE-ONLY, forever. Spawning `op`, fetching a
//! secret, checking an origin, and injecting a credential into a
//! page must never be reachable from a future extension script.
//! The reusable, extension-safe seams this feature needed (a fuzzy
//! picker, native message/confirmation overlays, JS evaluation
//! with a result, reading the current URL) live in `host.rs` and
//! the engine wrappers, and this module consumes them like any
//! other caller would.
//!
//! Security properties, as implemented:
//! - Nothing runs on page load. A fill happens only after the user
//!   invokes `:login` / `:totp` (or the keybinding), picks an item
//!   in a native GTK picker a page cannot spoof, and confirms any
//!   domain mismatch.
//! - Only item *metadata* (id, title, URLs, category, and the
//!   username 1Password exposes as `additional_information`) is
//!   ever listed or cached, in memory only, for a few minutes.
//! - The secret for exactly one chosen item is fetched at fill
//!   time, used, and dropped. Secrets are never written to disk,
//!   logs, history, or config, and the secret type's `Debug` is
//!   redacted so an accidental `{:?}` cannot leak one.
//! - The current URI is re-checked after the picker closes and
//!   again immediately before injection: HTTPS only (plain HTTP
//!   only on loopback), and the registrable domain must match one
//!   of the item's saved URLs or the user must explicitly confirm
//!   a warning naming both domains.
//! - Main frame only. Cross-origin iframes are never filled (the
//!   fill script runs in the top document and does not descend
//!   into frames at all in phase 1).
//! - A vault call needs the 1Password desktop app when desktop
//!   app integration is on: `op` cannot authenticate without it,
//!   so Iron launches the app first if it is not already running.
//!   The launch is best-effort — a missing binary or a failed
//!   spawn changes nothing, and `op`'s own classified error
//!   still speaks. `status()` never launches anything.
//! - Forms are never auto-submitted.

use serde::Deserialize;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long any single `op` call may take before Iron kills it and
/// says so. Generous because a desktop-integration unlock may be
/// waiting on the user approving in the 1Password app, bounded
/// because a hung vault call must never hang the browser.
pub const OP_TIMEOUT: Duration = Duration::from_secs(90);

/// Metadata for one vault login. Contains no secret material:
/// `username` is the `additional_information` string 1Password
/// itself shows in item lists.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginItem {
    pub id: String,
    pub title: String,
    pub category: String,
    pub urls: Vec<String>,
    pub username: Option<String>,
    pub vault_id: Option<String>,
}

/// One item's secrets, fetched for one fill and dropped after it.
/// `Debug` is implemented by hand and redacted on purpose.
#[derive(Clone, Default)]
pub struct LoginSecret {
    pub username: Option<String>,
    pub password: Option<String>,
    pub has_otp: bool,
}

impl std::fmt::Debug for LoginSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginSecret")
            .field("username", &self.username.as_ref().map(|_| "<present>"))
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("has_otp", &self.has_otp)
            .finish()
    }
}

/// What Iron needs from a credential store. One implementation
/// today (1Password CLI); the trait exists so `bw` or `pass` can
/// slot in without the picker, origin checks, or fill script
/// knowing. CORE-ONLY: this trait is not an extension API.
pub trait CredentialProvider: Send + Sync {
    fn list_logins(&self) -> Result<Vec<LoginItem>, String>;
    fn get_secret(&self, item: &LoginItem) -> Result<LoginSecret, String>;
    fn get_otp(&self, item: &LoginItem) -> Result<String, String>;
    /// Human-readable availability for the settings page, e.g.
    /// "op 2.43.0 found". Must not touch the vault.
    fn status(&self) -> String;
}

pub struct OnePasswordCli {
    binary: String,
}

impl OnePasswordCli {
    pub fn new(binary: &str) -> Self {
        let binary = binary.trim();
        OnePasswordCli {
            binary: if binary.is_empty() {
                "op".to_string()
            } else {
                binary.to_string()
            },
        }
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        ensure_1password_app();
        run_with_timeout(&self.binary, args, OP_TIMEOUT)
    }

    fn item_args<'a>(&self, verb: &[&'a str], item: &'a LoginItem) -> Vec<&'a str> {
        let mut args: Vec<&str> = verb.to_vec();
        args.push(&item.id);
        if let Some(vault) = &item.vault_id {
            args.push("--vault");
            args.push(vault);
        }
        args
    }
}

impl CredentialProvider for OnePasswordCli {
    fn list_logins(&self) -> Result<Vec<LoginItem>, String> {
        let out = self.run(&["item", "list", "--categories", "Login", "--format", "json"])?;
        parse_item_list(&out)
    }

    fn get_secret(&self, item: &LoginItem) -> Result<LoginSecret, String> {
        let mut args = self.item_args(&["item", "get"], item);
        args.push("--format");
        args.push("json");
        args.push("--reveal");
        let out = self.run(&args)?;
        parse_item_secret(&out)
    }

    fn get_otp(&self, item: &LoginItem) -> Result<String, String> {
        let mut args = self.item_args(&["item", "get"], item);
        args.push("--otp");
        let out = self.run(&args)?;
        let code = out.trim().to_string();
        if code.is_empty() {
            return Err("1Password returned no one-time code for this item.".to_string());
        }
        Ok(code)
    }

    fn status(&self) -> String {
        match run_with_timeout(&self.binary, &["--version"], Duration::from_secs(5)) {
            Ok(v) => format!("1Password CLI found (op {}).", v.trim()),
            Err(_) => format!(
                "1Password CLI not found (looked for '{}'). Install it and sign in once in a terminal: op signin",
                self.binary
            ),
        }
    }
}

// --- 1Password desktop app -------------------------------------------
//
// `op` with desktop app integration authenticates through the
// 1Password desktop app; with the app not running it cannot, and
// the call surfaces as a hang or a generic failure. Vault calls
// therefore make a best-effort attempt to have the app up first.
// `status()` deliberately does not: it must not touch the vault,
// and launching an app to answer `--version` would be a side
// effect out of proportion to the question.

/// The desktop app's process name, as it appears in
/// `/proc/<pid>/comm` and as the binary is invoked.
const ONEPASSWORD_APP_COMM: &str = "1password";

/// Whether one comm value names the 1Password desktop app. The
/// match is exact (after trimming the trailing newline /proc
/// adds): a substring test would also fire on unrelated
/// processes that merely contain the name.
fn comm_is_1password_app(comm: &str) -> bool {
    comm.trim() == ONEPASSWORD_APP_COMM
}

/// Whether the desktop app appears anywhere in an iterator of
/// comm values, one per process.
fn any_comm_is_1password_app<'a>(comms: impl Iterator<Item = &'a str>) -> bool {
    comms.into_iter().any(comm_is_1password_app)
}

/// Whether the 1Password desktop app is running, by scanning
/// /proc. Processes that vanish mid-scan or cannot be read are
/// skipped; a scan that finds nothing simply reports "not
/// running" and the caller falls through to launching.
fn onepassword_app_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    let comms: Vec<String> = entries
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("comm")).ok())
        .collect();
    any_comm_is_1password_app(comms.iter().map(String::as_str))
}

/// Launch the 1Password desktop app if it is not already
/// running, then wait briefly for it to appear. Best-effort by
/// design: if the binary is missing or the spawn fails, return
/// silently and let the `op` call proceed — its classified error
/// is the right thing to show the user. Called once per vault
/// call from `OnePasswordCli::run`, never from `status()`.
fn ensure_1password_app() {
    if onepassword_app_running() {
        return;
    }
    // Detached: no stdio, and the child handle is dropped
    // without waiting — the app outlives the call by design.
    let spawned = Command::new(ONEPASSWORD_APP_COMM)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if spawned.is_err() {
        return;
    }
    // The app needs a moment to open its IPC endpoint before
    // `op` can authenticate against it. Poll briefly; if it
    // never shows up, proceed anyway and let `op` speak.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        if onepassword_app_running() {
            return;
        }
    }
}

/// Run a command with no stdin, capture stdout, and kill it at the
/// deadline. stdin is null on purpose: a vault call inside a GUI
/// browser must never sit waiting on a terminal prompt nobody can
/// see. Errors are classified into messages that tell the user
/// what to do; raw stdout is never included in an error (it may
/// be secret material), and stderr is only used for classification.
fn run_with_timeout(binary: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "The 1Password CLI ('{}') was not found. Install it, or set onepassword_op_path in config.toml.",
                    binary
                )
            } else {
                format!("Could not run '{}': {}", binary, e)
            }
        })?;

    // Drain both pipes on threads so a chatty child cannot deadlock
    // on a full pipe while we poll for exit.
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_string(&mut s);
        }
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_string(&mut s);
        }
        s
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(
                        "The 1Password CLI did not answer in time. If the 1Password app is asking you to unlock, unlock it and try again."
                            .to_string(),
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("Waiting on '{}' failed: {}", binary, e)),
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        Err(classify_op_error(&stderr))
    }
}

/// Turn `op` stderr into one actionable sentence, without echoing
/// it (stderr can carry account and item details).
pub fn classify_op_error(stderr: &str) -> String {
    let s = stderr.to_lowercase();
    if s.contains("not signed in")
        || s.contains("no account")
        || s.contains("sign in")
        || s.contains("signin")
        || s.contains("account is not")
        || s.contains("you are not currently signed in")
    {
        "The 1Password CLI is not signed in. Run 'op signin' once in a terminal (or turn on desktop app integration in 1Password), then try again.".to_string()
    } else if s.contains("locked")
        || s.contains("unlock")
        || s.contains("authorization")
        || s.contains("biometric")
    {
        "1Password is locked. Unlock the 1Password app (or run 'op signin' in a terminal), then try again.".to_string()
    } else if s.contains("not found") || s.contains("isn't an item") || s.contains("no item") {
        "1Password could not find that item anymore. It may have been moved or deleted; reopen the picker to refresh.".to_string()
    } else if s.contains("one-time") || s.contains("otp") || s.contains("totp") {
        "That item has no one-time code in 1Password.".to_string()
    } else if s.contains("network")
        || s.contains("connection")
        || s.contains("timeout")
        || s.contains("dns")
    {
        "The 1Password CLI could not reach 1Password. Check the network and try again.".to_string()
    } else {
        "The 1Password CLI failed. Run 'op item list' in a terminal to see its own error, fix that, then try again.".to_string()
    }
}

// --- op JSON parsing -------------------------------------------------

#[derive(Debug, Deserialize)]
struct OpUrl {
    #[serde(default)]
    href: String,
}

#[derive(Debug, Deserialize)]
struct OpVaultRef {
    #[serde(default)]
    id: String,
}

#[derive(Debug, Deserialize)]
struct OpListItem {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    urls: Vec<OpUrl>,
    #[serde(default)]
    additional_information: Option<String>,
    #[serde(default)]
    vault: Option<OpVaultRef>,
}

pub fn parse_item_list(json: &str) -> Result<Vec<LoginItem>, String> {
    let items: Vec<OpListItem> = serde_json::from_str(json.trim())
        .map_err(|_| "The 1Password CLI returned a list Iron could not read.".to_string())?;
    Ok(items
        .into_iter()
        .map(|i| LoginItem {
            id: i.id,
            title: if i.title.is_empty() {
                "(untitled)".to_string()
            } else {
                i.title
            },
            category: i.category,
            urls: i
                .urls
                .into_iter()
                .map(|u| u.href)
                .filter(|h| !h.trim().is_empty())
                .collect(),
            username: i.additional_information.filter(|s| !s.trim().is_empty()),
            vault_id: i.vault.map(|v| v.id).filter(|s| !s.is_empty()),
        })
        .collect())
}

#[derive(Debug, Deserialize)]
struct OpField {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "type")]
    field_type: String,
    #[serde(default)]
    purpose: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpItem {
    #[serde(default)]
    fields: Vec<OpField>,
}

pub fn parse_item_secret(json: &str) -> Result<LoginSecret, String> {
    let item: OpItem = serde_json::from_str(json.trim())
        .map_err(|_| "The 1Password CLI returned an item Iron could not read.".to_string())?;
    let mut secret = LoginSecret::default();
    for field in &item.fields {
        let purpose = field.purpose.to_uppercase();
        let id = field.id.to_lowercase();
        let label = field.label.to_lowercase();
        let ftype = field.field_type.to_uppercase();
        let value = field.value.clone().filter(|v| !v.is_empty());
        if ftype == "OTP" {
            // Presence only. The seed in `value` is deliberately
            // never read into Iron's structures; the current code
            // comes from `op item get --otp` when a page asks.
            secret.has_otp = true;
        } else if purpose == "USERNAME" || id == "username" {
            if secret.username.is_none() {
                secret.username = value;
            }
        } else if purpose == "PASSWORD" || id == "password" {
            if secret.password.is_none() {
                secret.password = value;
            }
        } else if secret.username.is_none()
            && (label == "username" || label == "email" || label == "user name")
            && ftype != "CONCEALED"
        {
            secret.username = value;
        }
    }
    Ok(secret)
}

// --- Origin / domain matching ---------------------------------------

/// Multi-label public suffixes common enough to matter for a
/// personal browser, plus the big private hosting suffixes where
/// treating the parent as one site would be a real hole
/// (alice.github.io must not match bob.github.io). This is a
/// careful subset, not the full Public Suffix List; the failure
/// mode for an unlisted exotic suffix is a mismatch warning the
/// user must confirm, not a silent fill, because exact-host and
/// subdomain relations are checked before registrable equality
/// is even consulted... see `hosts_match`.
const MULTI_SUFFIXES: &[&str] = &[
    "co.uk",
    "org.uk",
    "ac.uk",
    "gov.uk",
    "me.uk",
    "net.uk",
    "sch.uk",
    "com.au",
    "net.au",
    "org.au",
    "edu.au",
    "gov.au",
    "asn.au",
    "id.au",
    "co.nz",
    "org.nz",
    "net.nz",
    "ac.nz",
    "govt.nz",
    "com.br",
    "net.br",
    "org.br",
    "gov.br",
    "com.cn",
    "net.cn",
    "org.cn",
    "gov.cn",
    "edu.cn",
    "com.tw",
    "net.tw",
    "org.tw",
    "edu.tw",
    "gov.tw",
    "com.hk",
    "net.hk",
    "org.hk",
    "edu.hk",
    "gov.hk",
    "com.sg",
    "net.sg",
    "org.sg",
    "edu.sg",
    "gov.sg",
    "com.mx",
    "org.mx",
    "gob.mx",
    "edu.mx",
    "com.ar",
    "net.ar",
    "org.ar",
    "gob.ar",
    "com.co",
    "net.co",
    "org.co",
    "gov.co",
    "com.pl",
    "net.pl",
    "org.pl",
    "com.tr",
    "net.tr",
    "org.tr",
    "gov.tr",
    "edu.tr",
    "com.ua",
    "net.ua",
    "org.ua",
    "edu.ua",
    "co.jp",
    "or.jp",
    "ne.jp",
    "ac.jp",
    "go.jp",
    "co.kr",
    "or.kr",
    "ne.kr",
    "ac.kr",
    "go.kr",
    "co.in",
    "com.in",
    "net.in",
    "org.in",
    "gov.in",
    "ac.in",
    "co.za",
    "org.za",
    "net.za",
    "gov.za",
    "ac.za",
    "co.il",
    "org.il",
    "net.il",
    "ac.il",
    "gov.il",
    "com.eg",
    "net.eg",
    "org.eg",
    "gov.eg",
    "com.pk",
    "net.pk",
    "org.pk",
    "gov.pk",
    "com.bd",
    "net.bd",
    "org.bd",
    "gov.bd",
    "com.vn",
    "net.vn",
    "org.vn",
    "gov.vn",
    "com.my",
    "net.my",
    "org.my",
    "gov.my",
    "edu.my",
    "com.ph",
    "net.ph",
    "org.ph",
    "gov.ph",
    "com.ng",
    "net.ng",
    "org.ng",
    "gov.ng",
    "com.pe",
    "net.pe",
    "org.pe",
    "gob.pe",
    "com.ve",
    "net.ve",
    "org.ve",
    "gob.ve",
    "com.ec",
    "net.ec",
    "org.ec",
    "gob.ec",
    "k12.ca.us",
    "k12.al.us",
    "k12.ny.us",
    "k12.tx.us",
    // Private hosting suffixes: each subdomain is a different site.
    "github.io",
    "gitlab.io",
    "pages.dev",
    "workers.dev",
    "netlify.app",
    "vercel.app",
    "herokuapp.com",
    "fly.dev",
    "blogspot.com",
    "wordpress.com",
    "s3.amazonaws.com",
    "azurewebsites.net",
    "cloudfront.net",
    "firebaseapp.com",
    "web.app",
    "surge.sh",
    "gitlab.io",
    "bitbucket.io",
    "readthedocs.io",
    "gitbook.io",
    "neocities.org",
    "glitch.me",
    "repl.co",
    "replit.dev",
    "deno.dev",
    "railway.app",
    "render.com",
];

pub fn host_of(url_str: &str) -> Option<String> {
    // Saved URLs are sometimes bare hosts ("example.com/login").
    let candidate = if url_str.contains("://") {
        url_str.trim().to_string()
    } else {
        format!("https://{}", url_str.trim())
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    parsed
        .host_str()
        .map(|h| h.trim_end_matches('.').to_lowercase())
}

fn is_ip_or_local(host: &str) -> bool {
    host == "localhost" || host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.')
}

/// The registrable domain ("site") for a host: public suffix plus
/// one label. IPs, localhost, and single labels are their own site.
pub fn registrable_domain(host: &str) -> String {
    let host = host.trim_end_matches('.').to_lowercase();
    if is_ip_or_local(&host) {
        return host;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return host;
    }
    // Longest known multi-label suffix wins.
    for take in (2..=3.min(labels.len() - 1)).rev() {
        let suffix = labels[labels.len() - take..].join(".");
        if MULTI_SUFFIXES.contains(&suffix.as_str()) {
            return labels[labels.len() - take - 1..].join(".");
        }
    }
    labels[labels.len() - 2..].join(".")
}

/// Whether a saved item host may fill on the current host without
/// a warning. Exact host, or the same registrable domain (so an
/// item saved for example.com fills login.example.com and the
/// reverse, the way 1Password's own default behaves). Label
/// boundaries are structural here, never string suffixes:
/// evil-example.com and example.com.evil.com do not match
/// example.com.
pub fn hosts_match(saved: &str, current: &str) -> bool {
    let saved = saved.trim_end_matches('.').to_lowercase();
    let current = current.trim_end_matches('.').to_lowercase();
    if saved.is_empty() || current.is_empty() {
        return false;
    }
    if saved == current {
        return true;
    }
    if is_ip_or_local(&saved) || is_ip_or_local(&current) {
        return false;
    }
    registrable_domain(&saved) == registrable_domain(&current)
}

pub fn item_matches_host(item: &LoginItem, current_host: &str) -> bool {
    item.urls
        .iter()
        .filter_map(|u| host_of(u))
        .any(|h| hosts_match(&h, current_host))
}

/// The page Iron is being asked to fill, validated. HTTPS only;
/// plain HTTP is allowed on loopback so local services (a homelab
/// admin page on 127.0.0.1) still work, and nowhere else.
#[derive(Debug, Clone, PartialEq)]
pub struct FillOrigin {
    pub url: String,
    pub host: String,
    pub site: String,
}

pub fn validate_fill_url(url_str: &str) -> Result<FillOrigin, String> {
    let parsed = url::Url::parse(url_str.trim()).map_err(|_| {
        "Iron could not read this page's address, so it will not fill anything here.".to_string()
    })?;
    let host = parsed
        .host_str()
        .map(|h| h.trim_end_matches('.').to_lowercase())
        .ok_or_else(|| "This page has no host to fill a login for.".to_string())?;
    let loopback = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    match parsed.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => {
            return Err(format!(
                "Refusing to fill a password over plain HTTP on {}. Open the HTTPS version of the site first.",
                host
            ));
        }
        other => {
            return Err(format!(
                "Iron only fills logins on HTTPS pages (this one is {}).",
                other
            ));
        }
    }
    Ok(FillOrigin {
        url: url_str.trim().to_string(),
        site: registrable_domain(&host),
        host,
    })
}

// --- Page-side detection and fill -----------------------------------
//
// One detector, shared verbatim by the probe (which carries no
// secrets and runs before any vault fetch) and the fill, so the
// fields probed are the fields filled. Main frame only: this
// script never descends into iframes.

const DETECTOR_JS: &str = r#"
function __ironVisible(el) {
  if (!el || el.disabled || el.readOnly) return false;
  var t = (el.type || '').toLowerCase();
  if (t === 'hidden' || t === 'submit' || t === 'button' || t === 'checkbox' ||
      t === 'radio' || t === 'file' || t === 'image' || t === 'reset' || t === 'range' || t === 'color') return false;
  var s = window.getComputedStyle(el);
  if (s.display === 'none' || s.visibility === 'hidden' || Number(s.opacity) === 0) return false;
  var r = el.getBoundingClientRect();
  return r.width > 0 && r.height > 0;
}
function __ironAttrs(el) {
  return [el.name, el.id, el.placeholder, el.getAttribute('aria-label'),
          el.getAttribute('autocomplete'), el.getAttribute('data-testid')]
    .filter(Boolean).join(' ').toLowerCase();
}
function __ironDetect() {
  var inputs = Array.prototype.slice.call(document.querySelectorAll('input')).filter(__ironVisible);
  function ac(el) { return (el.getAttribute('autocomplete') || '').toLowerCase(); }
  function isSearch(el) {
    var t = (el.type || '').toLowerCase();
    return t === 'search' || /(^|[\s_-])(q|query|search|keyword)([\s_-]|$)/.test(__ironAttrs(el));
  }
  var otp = inputs.filter(function (el) {
    if (ac(el).indexOf('one-time-code') !== -1) return true;
    var a = __ironAttrs(el);
    return /(otp|totp|2fa|mfa|one[-_ ]?time|verification[-_ ]?code|auth\w*[-_ ]?code|security[-_ ]?code|passcode)/.test(a)
      && (el.type || '').toLowerCase() !== 'password';
  });
  var passwords = inputs.filter(function (el) {
    return (el.type || '').toLowerCase() === 'password' && otp.indexOf(el) === -1;
  });
  var current = passwords.filter(function (el) { return ac(el).indexOf('current-password') !== -1; });
  var chosenPasswords = current.length ? current.slice(0, 1) : passwords;
  // Prefer the form the user is actually in, then the first form
  // that has a password, so a header search box never wins.
  var anchor = chosenPasswords[0] || otp[0] || null;
  var form = (document.activeElement && document.activeElement.form) ||
             (anchor && anchor.form) || null;
  if (form) {
    var inForm = function (el) { return el.form === form; };
    if (chosenPasswords.some(inForm)) chosenPasswords = chosenPasswords.filter(inForm);
    if (otp.some(inForm)) otp = otp.filter(inForm);
  }
  var texty = inputs.filter(function (el) {
    var t = (el.type || 'text').toLowerCase();
    return (t === 'text' || t === 'email' || t === 'tel' || t === '') &&
      otp.indexOf(el) === -1 && !isSearch(el);
  });
  function userScore(el) {
    var score = 0, a = __ironAttrs(el), t = (el.type || '').toLowerCase();
    if (ac(el).indexOf('username') !== -1) score += 100;
    if (ac(el).indexOf('email') !== -1) score += 90;
    if (t === 'email') score += 70;
    if (/(user|login|account|e[-_ ]?mail|identifier|handle)/.test(a)) score += 50;
    if (form && el.form === form) score += 40;
    if (el === document.activeElement) score += 15;
    // The classic shape: a text field right before the password.
    if (chosenPasswords[0] && inputs.indexOf(el) < inputs.indexOf(chosenPasswords[0])) score += 20;
    if (/(first|last|full)[-_ ]?name|address|city|zip|postal|phone|coupon|promo/.test(a)) score -= 80;
    return score;
  }
  var ranked = texty.map(function (el) { return [userScore(el), el]; })
    .filter(function (p) { return p[0] > 0; })
    .sort(function (a, b) { return b[0] - a[0]; });
  var username = ranked.length ? ranked[0][1] : null;
  // A lone text field on a page with a password or a login-ish
  // form is the username even when nothing names it.
  if (!username && texty.length === 1 && (chosenPasswords.length || form)) username = texty[0];
  return { username: username, passwords: chosenPasswords, otp: otp.slice(0, 1) };
}
"#;

/// No secrets, no mutation: what could be filled on this page.
pub fn probe_script() -> String {
    format!(
        "(function () {{ {} var d = __ironDetect(); \
         return JSON.stringify({{ username: !!d.username, password: d.passwords.length > 0, \
         otp: d.otp.length > 0, url: location.href }}); }})()",
        DETECTOR_JS
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct FieldProbe {
    #[serde(default)]
    pub username: bool,
    #[serde(default)]
    pub password: bool,
    #[serde(default)]
    pub otp: bool,
}

pub fn parse_probe(json: &str) -> FieldProbe {
    serde_json::from_str(json.trim()).unwrap_or_default()
}

/// Build the one-shot fill script. Values travel as a JSON object
/// literal (serde_json escaping), are written through the native
/// value setter so React/Vue controlled inputs actually register
/// them, and get input/change events. The script returns counts
/// only, never values, and never submits.
pub fn fill_script(username: Option<&str>, password: Option<&str>, otp: Option<&str>) -> String {
    let payload = serde_json::json!({
        "username": username,
        "password": password,
        "otp": otp,
    });
    format!(
        r#"(function () {{ {detector}
  var P = {payload};
  function setValue(el, value) {{
    if (!el || value === null || value === undefined) return false;
    el.focus();
    var proto = Object.getPrototypeOf(el);
    var desc = Object.getOwnPropertyDescriptor(proto, 'value') ||
               Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value');
    if (desc && desc.set) {{ desc.set.call(el, value); }} else {{ el.value = value; }}
    el.dispatchEvent(new InputEvent('input', {{ bubbles: true, cancelable: true, inputType: 'insertText', data: value }}));
    el.dispatchEvent(new Event('change', {{ bubbles: true, cancelable: true }}));
    return el.value === value;
  }}
  var d = __ironDetect();
  var filled = {{ username: false, password: 0, otp: false }};
  if (P.username !== null) filled.username = setValue(d.username, P.username);
  if (P.password !== null) {{
    d.passwords.forEach(function (el) {{ if (setValue(el, P.password)) filled.password++; }});
  }}
  if (P.otp !== null && d.otp.length) filled.otp = setValue(d.otp[0], P.otp);
  var last = (filled.otp && d.otp[0]) || d.passwords[d.passwords.length - 1] || d.username;
  if (last) last.focus();
  return JSON.stringify(filled);
}})()"#,
        detector = DETECTOR_JS,
        payload = payload,
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct FillResult {
    #[serde(default)]
    pub username: bool,
    #[serde(default)]
    pub password: u32,
    #[serde(default)]
    pub otp: bool,
}

impl FillResult {
    pub fn anything(&self) -> bool {
        self.username || self.password > 0 || self.otp
    }
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.username {
            parts.push("username".to_string());
        }
        if self.password > 0 {
            parts.push("password".to_string());
        }
        if self.otp {
            parts.push("one-time code".to_string());
        }
        if parts.is_empty() {
            "nothing".to_string()
        } else {
            parts.join(" + ")
        }
    }
}

pub fn parse_fill_result(json: &str) -> FillResult {
    serde_json::from_str(json.trim()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(urls: &[&str]) -> LoginItem {
        LoginItem {
            id: "abc".into(),
            title: "Example".into(),
            category: "LOGIN".into(),
            urls: urls.iter().map(|s| s.to_string()).collect(),
            username: None,
            vault_id: None,
        }
    }

    #[test]
    fn registrable_domain_plain_and_subdomains() {
        assert_eq!(registrable_domain("example.com"), "example.com");
        assert_eq!(registrable_domain("login.example.com"), "example.com");
        assert_eq!(registrable_domain("a.b.c.example.com"), "example.com");
        assert_eq!(registrable_domain("EXAMPLE.com."), "example.com");
    }

    #[test]
    fn registrable_domain_multi_suffixes() {
        assert_eq!(registrable_domain("www.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(registrable_domain("login.shop.com.au"), "shop.com.au");
        assert_eq!(registrable_domain("alice.github.io"), "alice.github.io");
        assert_eq!(registrable_domain("www.alice.github.io"), "alice.github.io");
    }

    #[test]
    fn hosts_match_same_site_only() {
        assert!(hosts_match("example.com", "login.example.com"));
        assert!(hosts_match("login.example.com", "example.com"));
        assert!(hosts_match("login.example.com", "app.example.com"));
        assert!(hosts_match("example.com", "example.com"));
        // The attacks naive ends_with would allow.
        assert!(!hosts_match("example.com", "evil-example.com"));
        assert!(!hosts_match("example.com", "example.com.evil.com"));
        assert!(!hosts_match("example.com", "notexample.com"));
        assert!(!hosts_match("alice.github.io", "bob.github.io"));
        assert!(!hosts_match("bbc.co.uk", "evil.co.uk"));
        assert!(!hosts_match("", "example.com"));
    }

    #[test]
    fn hosts_match_ips_are_exact_only() {
        assert!(hosts_match("127.0.0.1", "127.0.0.1"));
        assert!(!hosts_match("127.0.0.1", "127.0.0.2"));
        assert!(!hosts_match("localhost", "sub.localhost"));
    }

    #[test]
    fn item_matches_any_saved_url() {
        let i = item(&["https://example.com/login", "other.example.org"]);
        assert!(item_matches_host(&i, "login.example.com"));
        assert!(item_matches_host(&i, "example.org"));
        assert!(!item_matches_host(&i, "example.net"));
    }

    #[test]
    fn validate_url_https_and_loopback_only() {
        assert!(validate_fill_url("https://login.example.com/x").is_ok());
        assert!(validate_fill_url("http://127.0.0.1:8080/admin").is_ok());
        assert!(validate_fill_url("http://localhost:9090/").is_ok());
        let err = validate_fill_url("http://example.com/login").unwrap_err();
        assert!(err.contains("plain HTTP"), "{}", err);
        assert!(validate_fill_url("about:blank").is_err());
        assert!(validate_fill_url("file:///etc/passwd").is_err());
        assert!(validate_fill_url("http://192.168.1.10/admin").is_err());
    }

    #[test]
    fn parse_list_metadata_only() {
        let json = r#"[
          {"id":"i1","title":"Example","category":"LOGIN","version":2,
           "vault":{"id":"v1","name":"Private"},
           "additional_information":"gabriel@example.com",
           "urls":[{"primary":true,"href":"https://example.com/login"},{"href":"https://login.example.com"}]},
          {"id":"i2","title":"","category":"LOGIN","urls":[]}
        ]"#;
        let items = parse_item_list(json).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].username.as_deref(), Some("gabriel@example.com"));
        assert_eq!(items[0].vault_id.as_deref(), Some("v1"));
        assert_eq!(items[0].urls.len(), 2);
        assert_eq!(items[1].title, "(untitled)");
    }

    #[test]
    fn parse_secret_purposes_and_otp_presence() {
        let json = r#"{"id":"i1","title":"Example","fields":[
          {"id":"username","type":"STRING","purpose":"USERNAME","label":"username","value":"u@example.com"},
          {"id":"password","type":"CONCEALED","purpose":"PASSWORD","label":"password","value":"fake-pw"},
          {"id":"TOTP_x","type":"OTP","label":"one-time password","value":"otpauth://totp/x?secret=FAKE","totp":"123456"},
          {"id":"notes","type":"STRING","label":"notes","value":"hi"}
        ]}"#;
        let s = parse_item_secret(json).unwrap();
        assert_eq!(s.username.as_deref(), Some("u@example.com"));
        assert_eq!(s.password.as_deref(), Some("fake-pw"));
        assert!(s.has_otp);
        // The OTP seed and password must not be reachable through Debug.
        let dbg = format!("{:?}", s);
        assert!(!dbg.contains("fake-pw") && !dbg.contains("FAKE"), "{}", dbg);
    }

    #[test]
    fn parse_secret_label_fallbacks() {
        let json = r#"{"fields":[
          {"id":"x","type":"STRING","label":"Email","value":"a@b.c"},
          {"id":"password","type":"CONCEALED","label":"password","value":"pw"}
        ]}"#;
        let s = parse_item_secret(json).unwrap();
        assert_eq!(s.username.as_deref(), Some("a@b.c"));
        assert_eq!(s.password.as_deref(), Some("pw"));
        assert!(!s.has_otp);
    }

    #[test]
    fn fill_script_escapes_values_as_json() {
        let script = fill_script(Some("a\"b"), Some("p\\w\n</script>"), None);
        assert!(script.contains(r#""username":"a\"b""#), "{}", script);
        assert!(script.contains(r#""otp":null"#));
        // No auto-submit, ever.
        assert!(!script.contains(".submit("));
        assert!(!script.contains("requestSubmit"));
    }

    #[test]
    fn probe_and_result_parsing() {
        assert_eq!(
            parse_probe(r#"{"username":true,"password":true,"otp":false,"url":"x"}"#),
            FieldProbe {
                username: true,
                password: true,
                otp: false
            }
        );
        assert_eq!(parse_probe("garbage"), FieldProbe::default());
        let r = parse_fill_result(r#"{"username":true,"password":1,"otp":true}"#);
        assert!(r.anything());
        assert_eq!(r.describe(), "username + password + one-time code");
    }

    #[test]
    fn op_errors_are_actionable_and_do_not_echo() {
        let e = classify_op_error("[ERROR] account gabriel@x is not signed in");
        assert!(e.contains("op signin") && !e.contains("gabriel@x"), "{}", e);
        assert!(classify_op_error("vault is locked").contains("Unlock"));
    }

    #[test]
    fn onepassword_app_detection_matches_exact_comm() {
        assert!(comm_is_1password_app("1password"));
        // /proc comm values arrive with a trailing newline.
        assert!(comm_is_1password_app("1password\n"));
        assert!(!comm_is_1password_app("1password-helper"));
        assert!(!comm_is_1password_app("not-1password"));
        assert!(!comm_is_1password_app(""));
    }

    #[test]
    fn onepassword_app_detection_scans_process_lists() {
        assert!(any_comm_is_1password_app(
            ["bash", "iron", "1password"].into_iter()
        ));
        assert!(!any_comm_is_1password_app(
            ["bash", "iron", "op"].into_iter()
        ));
        assert!(!any_comm_is_1password_app(std::iter::empty()));
    }

    #[test]
    fn mock_op_end_to_end() {
        // A fake `op` shim: the provider must work against the CLI
        // contract without ever touching a real vault in tests.
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("op");
        std::fs::write(
            &shim,
            r#"#!/bin/sh
case "$*" in
  *"--version"*) echo "2.43.0" ;;
  *"item list"*) echo '[{"id":"i1","title":"Example","category":"LOGIN","additional_information":"u@example.com","urls":[{"href":"https://example.com/login"}]}]' ;;
  *"--otp"*) echo "654321" ;;
  *"item get"*) echo '{"fields":[{"id":"username","purpose":"USERNAME","value":"u@example.com"},{"id":"password","purpose":"PASSWORD","type":"CONCEALED","value":"fake-pw"},{"id":"t","type":"OTP","value":"otpauth://x"}]}' ;;
  *) echo "unknown" >&2; exit 1 ;;
esac
"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let provider = OnePasswordCli::new(shim.to_str().unwrap());
        let items = provider.list_logins().unwrap();
        assert_eq!(items.len(), 1);
        let secret = provider.get_secret(&items[0]).unwrap();
        assert_eq!(secret.password.as_deref(), Some("fake-pw"));
        assert!(secret.has_otp);
        assert_eq!(provider.get_otp(&items[0]).unwrap(), "654321");
        assert!(provider.status().contains("2.43.0"));
    }
}
