// src/webapp_notify.rs
//! Notification bridge for hosted web apps (see webapp.rs).
//!
//! WebKit raises page notifications through the WebView's
//! `show-notification` signal and then leaves presentation to the
//! embedder. The host bridges them to the desktop's notification
//! daemon over the session bus (`org.freedesktop.Notifications`,
//! served by Noctalia on Niello), titled with the hosted app's
//! identity rather than Iron's, so a message from an installed
//! app looks like it came from that app.
//!
//! The loop is closed in both directions:
//!
//! - Clicking the desktop notification (its `default` action)
//!   fires the WebKit notification's own click into the page and
//!   raises the app window.
//! - The daemon closing a notification (expiry, dismissal) tells
//!   WebKit it closed, and a notification the page closes itself
//!   is withdrawn from the daemon.
//!
//! If the session bus or the daemon is unreachable, `show` fails
//! soft: it returns `false` and WebKit's default handling (drop
//! the notification) applies. Nothing here blocks the UI thread
//! beyond the one synchronous `Notify` call, which the daemon
//! answers immediately; daemon *signals* are collected on a
//! dedicated thread and drained on the GTK thread by a timer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};

use gtk4::glib;
use gtk4::prelude::*;
use webkit6::Notification;
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::Value;
use zbus::MatchRule;

const NOTIF_DEST: &str = "org.freedesktop.Notifications";
const NOTIF_PATH: &str = "/org/freedesktop/Notifications";
const NOTIF_IFACE: &str = "org.freedesktop.Notifications";

enum DaemonEvent {
    /// The user activated the notification's default action.
    Invoked(u32),
    /// The daemon closed the notification (expired/dismissed).
    Closed(u32),
}

pub struct NotifyBridge {
    app_name: RefCell<String>,
    /// Icon name / desktop-entry id of the hosted app.
    app_id: String,
    raise_window: Rc<dyn Fn()>,
    conn: RefCell<Option<Connection>>,
    /// daemon notification id -> WebKit notification
    by_daemon: RefCell<HashMap<u32, Notification>>,
    /// WebKit notification id -> daemon notification id
    by_webkit: RefCell<HashMap<u64, u32>>,
    events: RefCell<Option<Receiver<DaemonEvent>>>,
}

impl NotifyBridge {
    pub fn new(app_name: String, app_id: String, raise_window: Rc<dyn Fn()>) -> Rc<Self> {
        Rc::new(Self {
            app_name: RefCell::new(app_name),
            app_id,
            raise_window,
            conn: RefCell::new(None),
            by_daemon: RefCell::new(HashMap::new()),
            by_webkit: RefCell::new(HashMap::new()),
            events: RefCell::new(None),
        })
    }

    /// The hosted app's display name, used as the notification's
    /// app name. Set once the real name is known (app.toml loads
    /// after the bridge exists).
    pub fn set_app_name(&self, name: &str) {
        *self.app_name.borrow_mut() = name.to_string();
    }

    fn connection(&self) -> Option<Connection> {
        if let Some(conn) = self.conn.borrow().as_ref() {
            return Some(conn.clone());
        }
        match Connection::session() {
            Ok(conn) => {
                *self.conn.borrow_mut() = Some(conn.clone());
                Some(conn)
            }
            Err(e) => {
                eprintln!("[webapp-notify] no session bus: {e}");
                None
            }
        }
    }

    /// Start the daemon-signal listener thread and the GTK-side
    /// drain timer. Idempotent; call once from the host.
    pub fn start(self: &Rc<Self>) {
        if self.events.borrow().is_some() {
            return;
        }
        let (tx, rx): (Sender<DaemonEvent>, Receiver<DaemonEvent>) = channel();
        *self.events.borrow_mut() = Some(rx);
        std::thread::Builder::new()
            .name("iron-webapp-notify".into())
            .spawn(move || signal_thread(tx))
            .map(|_| ())
            .unwrap_or_else(|e| eprintln!("[webapp-notify] listener thread failed: {e}"));

        let bridge = self.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
            bridge.drain_events();
            glib::ControlFlow::Continue
        });
    }

    fn drain_events(&self) {
        let mut pending = Vec::new();
        if let Some(rx) = self.events.borrow().as_ref() {
            while let Ok(ev) = rx.try_recv() {
                pending.push(ev);
            }
        }
        for ev in pending {
            match ev {
                DaemonEvent::Invoked(daemon_id) => {
                    if let Some(notif) = self.by_daemon.borrow_mut().remove(&daemon_id) {
                        self.by_webkit.borrow_mut().remove(&notif.id());
                        // Tell the page its notification was
                        // clicked, then surface the app.
                        notif.clicked();
                        (self.raise_window)();
                    }
                }
                DaemonEvent::Closed(daemon_id) => {
                    if let Some(notif) = self.by_daemon.borrow_mut().remove(&daemon_id) {
                        self.by_webkit.borrow_mut().remove(&notif.id());
                        // The daemon already closed it; keep
                        // WebKit's state consistent. This fires
                        // the notification's `closed` signal,
                        // whose handler finds both maps already
                        // cleaned and does nothing.
                        notif.close();
                    }
                }
            }
        }
    }

    /// Present one WebKit notification through the daemon.
    /// Returns true when the daemon accepted it.
    pub fn show(self: &Rc<Self>, notification: &Notification) -> bool {
        let Some(conn) = self.connection() else {
            return false;
        };
        let title = notification
            .title()
            .map(|t| t.to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.app_name.borrow().clone());
        let body = notification
            .body()
            .map(|b| b.to_string())
            .unwrap_or_default();

        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("desktop-entry", Value::new(self.app_id.as_str()));
        hints.insert("urgency", Value::new(1u8));

        // ("default", "") is the freedesktop convention for the
        // action fired when the notification body itself is clicked.
        let actions: Vec<&str> = vec!["default", ""];
        let result = conn.call_method(
            Some(NOTIF_DEST),
            NOTIF_PATH,
            Some(NOTIF_IFACE),
            "Notify",
            &(
                self.app_name.borrow().as_str(),
                0u32, // replaces_id: always a fresh notification
                self.app_id.as_str(),
                title.as_str(),
                body.as_str(),
                actions,
                hints,
                -1i32, // expire_timeout: daemon default
            ),
        );
        let daemon_id = match result {
            Ok(msg) => match msg.body().deserialize::<u32>() {
                Ok(id) => id,
                Err(e) => {
                    eprintln!("[webapp-notify] bad Notify reply: {e}");
                    return false;
                }
            },
            Err(e) => {
                eprintln!("[webapp-notify] Notify failed: {e}");
                return false;
            }
        };

        self.by_daemon
            .borrow_mut()
            .insert(daemon_id, notification.clone());
        self.by_webkit
            .borrow_mut()
            .insert(notification.id(), daemon_id);

        // Page-side close (the app withdrew its own notification):
        // withdraw it from the daemon too.
        let bridge = self.clone();
        notification.connect_closed(move |notif| {
            if let Some(daemon_id) = bridge.by_webkit.borrow_mut().remove(&notif.id()) {
                bridge.by_daemon.borrow_mut().remove(&daemon_id);
                if let Some(conn) = bridge.connection() {
                    let _ = conn.call_method(
                        Some(NOTIF_DEST),
                        NOTIF_PATH,
                        Some(NOTIF_IFACE),
                        "CloseNotification",
                        &(daemon_id,),
                    );
                }
            }
        });
        true
    }
}

/// Listen for ActionInvoked / NotificationClosed on a dedicated
/// connection and forward them to the GTK thread. Runs for the
/// life of the process; exits quietly when the bus goes away.
fn signal_thread(tx: Sender<DaemonEvent>) {
    let conn = match Connection::session() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[webapp-notify] listener: no session bus: {e}");
            return;
        }
    };
    let rule = match MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(NOTIF_DEST)
        .and_then(|b| b.interface(NOTIF_IFACE))
    {
        Ok(b) => b.build(),
        Err(e) => {
            eprintln!("[webapp-notify] listener: bad match rule: {e}");
            return;
        }
    };
    let iter = match MessageIterator::for_match_rule(rule, &conn, Some(64)) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("[webapp-notify] listener: cannot subscribe: {e}");
            return;
        }
    };
    for msg in iter {
        let Ok(msg) = msg else { continue };
        let Some(member) = msg.header().member().map(|m| m.to_string()) else {
            continue;
        };
        match member.as_str() {
            "ActionInvoked" => {
                if let Ok((id, action)) = msg.body().deserialize::<(u32, String)>() {
                    if action == "default" {
                        let _ = tx.send(DaemonEvent::Invoked(id));
                    }
                }
            }
            "NotificationClosed" => {
                if let Ok((id, _reason)) = msg.body().deserialize::<(u32, u32)>() {
                    let _ = tx.send(DaemonEvent::Closed(id));
                }
            }
            _ => {}
        }
    }
}
