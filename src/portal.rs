// src/portal.rs
//! Captive-portal (hotel / café Wi-Fi login) support.
//!
//! How portals actually work: the network intercepts the first
//! plain-HTTP request and redirects it to the portal's login page;
//! once the user completes that page, the wall drops. TLS requests
//! cannot be intercepted (that is the point of TLS), so a browser
//! that only ever loads HTTPS pages on a fresh network just fails
//! — which is exactly what Iron used to do, silently: there was no
//! probe, no error page, and no TLS-proceed path.
//!
//! The flow here: `:wifi-login` (or its keybinding) loads
//! `PROBE_URL` — a plain-HTTP connectivity-check address of the
//! kind Firefox uses — in the current view. Behind a portal, the
//! redirect chain lands on the login page inside Iron, where the
//! user completes it like any other page. On an open network the
//! probe simply returns its tiny success page.
//!
//! Portal login pages are frequently served over HTTPS with a
//! certificate that is self-signed, expired, or issued for a
//! different host. While a portal login is in progress (armed by
//! `begin_wifi_login`, disarmed when an HTTPS page finishes
//! loading), a TLS failure raises a one-time, user-confirmed
//! prompt; confirming registers a per-host certificate exception
//! with the network session (`allow_tls_certificate_for_host`)
//! and reloads. Outside the portal flow, TLS errors keep WebKit's
//! default behaviour — fail, no prompt — and nothing here weakens
//! certificate verification globally.

/// Plain-HTTP connectivity-check URL whose only job is to be
/// intercepted. Firefox's canonical portal-detection address.
pub const PROBE_URL: &str = "http://detectportal.firefox.com/canonical.html";
