//! The :login / :totp flow. CORE-ONLY, like autofill.rs: this is
//! the code that decides a credential may move, so it is never
//! extension-reachable. It consumes the extension-safe host seams
//! (picker, message, confirmation, busy overlay, spawn_blocking,
//! JS-with-result) exactly as a future extension would, which is
//! the point of those seams existing.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::Overlay;

use crate::autofill::{
    self, CredentialProvider, FieldProbe, FillOrigin, LoginItem, OnePasswordCli,
};
use crate::config::Config;
use crate::engine::Browser;
use crate::host;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FillMode {
    Login,
    TotpOnly,
}

/// In-memory metadata cache: `op item list` is not instant, and a
/// multi-step login asks twice in a minute. Metadata only, five
/// minutes, keyed by the binary path so a config change cannot
/// serve another store's items. Secrets are never cached.
static METADATA_CACHE: Mutex<Option<(String, Instant, Vec<LoginItem>)>> = Mutex::new(None);
const CACHE_TTL: Duration = Duration::from_secs(300);

fn cached(binary: &str) -> Option<Vec<LoginItem>> {
    let cache = METADATA_CACHE.lock().ok()?;
    let (path, at, items) = cache.as_ref()?;
    if path == binary && at.elapsed() < CACHE_TTL {
        Some(items.clone())
    } else {
        None
    }
}

fn store_cache(binary: &str, items: &[LoginItem]) {
    if let Ok(mut cache) = METADATA_CACHE.lock() {
        *cache = Some((binary.to_string(), Instant::now(), items.to_vec()));
    }
}

#[derive(Clone)]
struct Ctx {
    overlay: Overlay,
    browser: Browser,
    binary: String,
    mode: FillMode,
    origin: FillOrigin,
}

impl Ctx {
    fn message(&self, title: &str, body: String) {
        let browser = self.browser.clone();
        host::show_message(&self.overlay, title, &body, move || browser.grab_focus());
    }
    fn fail(&self, body: String) {
        self.message("1Password", body);
    }
    /// The page must still be the page the user invoked this on.
    /// Checked after the picker, after the vault call, and the
    /// fill script is built only from a passing check.
    fn still_here(&self) -> Result<FillOrigin, String> {
        let now = autofill::validate_fill_url(&self.browser.get_url())?;
        if now.host != self.origin.host {
            return Err(format!(
                "The page changed from {} to {} while the picker was open, so Iron filled nothing. Run :login again on the page you mean.",
                self.origin.host, now.host
            ));
        }
        Ok(now)
    }
}

pub fn start(overlay: &Overlay, browser: Browser, cfg: Rc<RefCell<Config>>, mode: FillMode) {
    let (enabled, binary) = {
        let c = cfg.borrow();
        (
            c.onepassword_enabled,
            c.onepassword_op_path.trim().to_string(),
        )
    };
    let origin = match autofill::validate_fill_url(&browser.get_url()) {
        Ok(o) => o,
        Err(e) => {
            let b = browser.clone();
            host::show_message(overlay, "1Password", &e, move || b.grab_focus());
            return;
        }
    };
    let ctx = Ctx {
        overlay: overlay.clone(),
        browser,
        binary,
        mode,
        origin,
    };
    if !enabled {
        ctx.fail("1Password autofill is turned off in Settings.".to_string());
        return;
    }
    if !ctx.browser.is_webkit() {
        ctx.fail(
            "This is a Chromium-engine tab. 1Password fill works in WebKit tabs only for now."
                .to_string(),
        );
        return;
    }

    if let Some(items) = cached(&ctx.binary) {
        pick(ctx, items);
        return;
    }
    let busy = host::show_busy(
        &ctx.overlay,
        "1Password",
        "Asking the 1Password CLI for your logins. If 1Password asks you to unlock, unlock it there.",
    );
    let binary = ctx.binary.clone();
    host::spawn_blocking(
        move || OnePasswordCli::new(&binary).list_logins(),
        move |result| {
            busy.unparent();
            match result {
                Ok(items) => {
                    store_cache(&ctx.binary, &items);
                    pick(ctx, items);
                }
                Err(e) => ctx.fail(e),
            }
        },
    );
}

fn pick(ctx: Ctx, items: Vec<LoginItem>) {
    if items.is_empty() {
        ctx.fail("1Password returned no Login items.".to_string());
        return;
    }
    // The page may have moved while op was unlocking.
    if let Err(e) = ctx.still_here() {
        ctx.fail(e);
        return;
    }
    let picker_items: Vec<host::PickerItem> = items
        .iter()
        .map(|item| {
            let matched = autofill::item_matches_host(item, &ctx.origin.host);
            let hosts: Vec<String> = item
                .urls
                .iter()
                .filter_map(|u| autofill::host_of(u))
                .collect();
            let mut secondary = String::new();
            if let Some(u) = &item.username {
                secondary.push_str(u);
            }
            if let Some(h) = hosts.first() {
                if !secondary.is_empty() {
                    secondary.push_str("  ·  ");
                }
                secondary.push_str(h);
            }
            if matched {
                if !secondary.is_empty() {
                    secondary.push_str("  ·  ");
                }
                secondary.push_str("matches this site");
            }
            host::PickerItem {
                primary: item.title.clone(),
                secondary,
                search_text: format!(
                    "{} {} {}",
                    item.title,
                    item.username.as_deref().unwrap_or(""),
                    hosts.join(" ")
                ),
                pinned: matched,
            }
        })
        .collect();
    let any_match = picker_items.iter().any(|i| i.pinned);
    let title = match ctx.mode {
        FillMode::Login => format!("1Password login — {}", ctx.origin.host),
        FillMode::TotpOnly => format!("1Password one-time code — {}", ctx.origin.host),
    };
    let placeholder = if any_match {
        "Filter logins (★ matches this site)..."
    } else {
        "No login saved for this site — filter all logins..."
    };
    let items = Rc::new(items);
    let ctx_pick = ctx.clone();
    let ctx_cancel = ctx.clone();
    host::show_picker(
        &ctx.overlay,
        &title,
        placeholder,
        picker_items,
        move |idx| {
            if let Some(item) = items.get(idx).cloned() {
                chosen(ctx_pick, item);
            }
        },
        move || ctx_cancel.browser.grab_focus(),
    );
}

fn chosen(ctx: Ctx, item: LoginItem) {
    if let Err(e) = ctx.still_here() {
        ctx.fail(e);
        return;
    }
    if autofill::item_matches_host(&item, &ctx.origin.host) {
        probe(ctx, item);
        return;
    }
    let saved: Vec<String> = item
        .urls
        .iter()
        .filter_map(|u| autofill::host_of(u))
        .collect();
    let saved_text = if saved.is_empty() {
        "no website at all".to_string()
    } else {
        saved.join(", ")
    };
    let ctx_ok = ctx.clone();
    let ctx_no = ctx.clone();
    let item_ok = item.clone();
    host::show_confirmation(
        &ctx.overlay,
        "This login is for a different site",
        &format!(
            "\"{}\" is saved for {}, but this page is {}.\n\nFilling it here hands that password to {}. Only do this if you know these are the same service.",
            item.title, saved_text, ctx.origin.host, ctx.origin.host
        ),
        "Fill anyway",
        move || probe(ctx_ok, item_ok),
        move || ctx_no.browser.grab_focus(),
    );
}

/// Probe the page (no secrets in hand yet), then fetch exactly
/// what this page can take.
fn probe(ctx: Ctx, item: LoginItem) {
    let ctx_cb = ctx.clone();
    ctx.browser
        .execute_js_with_result(&autofill::probe_script(), move |result| {
            let probe = match result {
                Ok(json) => autofill::parse_probe(&json),
                Err(e) => {
                    ctx_cb.fail(format!("Iron could not inspect this page's form: {}", e));
                    return;
                }
            };
            match ctx_cb.mode {
                FillMode::TotpOnly if !probe.otp => {
                    ctx_cb.fail(
                        "No one-time-code field found on this page. If the code boxes are split one digit per box, phase 1 cannot fill those yet."
                            .to_string(),
                    );
                }
                FillMode::Login if !probe.username && !probe.password && !probe.otp => {
                    ctx_cb.fail(
                        "No login form found on this page. Iron fills the main frame only, so a login inside an embedded frame will not be seen yet."
                            .to_string(),
                    );
                }
                _ => fetch(ctx_cb, item, probe),
            }
        });
}

fn fetch(ctx: Ctx, item: LoginItem, probe: FieldProbe) {
    let busy = host::show_busy(&ctx.overlay, "1Password", "Fetching the chosen login...");
    let binary = ctx.binary.clone();
    let mode = ctx.mode;
    let item_work = item.clone();
    host::spawn_blocking(
        move || -> Result<(Option<autofill::LoginSecret>, Option<String>), String> {
            let provider = OnePasswordCli::new(&binary);
            match mode {
                // A code-only fill never fetches the password.
                FillMode::TotpOnly => Ok((None, Some(provider.get_otp(&item_work)?))),
                FillMode::Login => {
                    let secret = provider.get_secret(&item_work)?;
                    let otp = if probe.otp && secret.has_otp {
                        provider.get_otp(&item_work).ok()
                    } else {
                        None
                    };
                    Ok((Some(secret), otp))
                }
            }
        },
        move |result| {
            busy.unparent();
            match result {
                Ok((secret, otp)) => fill(ctx, item, probe, secret, otp),
                Err(e) => ctx.fail(e),
            }
        },
    );
}

fn fill(
    ctx: Ctx,
    item: LoginItem,
    probe: FieldProbe,
    secret: Option<autofill::LoginSecret>,
    otp: Option<String>,
) {
    // Last origin check, immediately before a secret exists in a
    // script string.
    if let Err(e) = ctx.still_here() {
        ctx.fail(e);
        return;
    }
    let username = if probe.username {
        secret
            .as_ref()
            .and_then(|s| s.username.clone())
            .or_else(|| item.username.clone())
    } else {
        None
    };
    let password = if probe.password {
        secret.as_ref().and_then(|s| s.password.clone())
    } else {
        None
    };
    if username.is_none() && password.is_none() && otp.is_none() {
        ctx.fail(format!(
            "\"{}\" has nothing this page can take (no username, password, or one-time code for the fields here).",
            item.title
        ));
        return;
    }
    let script = autofill::fill_script(username.as_deref(), password.as_deref(), otp.as_deref());
    // `secret`, `username`, `password`, `otp` drop at the end of
    // this function; the script string drops with the call below.
    let ctx_cb = ctx.clone();
    ctx.browser.execute_js_with_result(&script, move |result| {
        match result {
            Ok(json) => {
                let filled = autofill::parse_fill_result(&json);
                if filled.anything() {
                    // Visible fields are the confirmation; an
                    // overlay here would only steal the focus the
                    // fill just placed. Never auto-submit.
                    ctx_cb.browser.grab_focus();
                } else {
                    ctx_cb.fail(
                        "The form changed before Iron could fill it. Run :login again.".to_string(),
                    );
                }
            }
            Err(e) => ctx_cb.fail(format!("The fill script failed on this page: {}", e)),
        }
    });
}
