# Iron as a web-app runtime

Iron hosts installed web apps; **Ingot** (a separate app) creates
and manages them. This document is the contract between the two.
The same text lives in code comments in `src/webapp.rs` — if they
ever disagree, the code is what runs, and this file should be
fixed to match.

## Pieces of an installed app

| Piece | Location |
| --- | --- |
| Profile directory | `~/.local/share/iron-webapps/<slug>/` |
| App config | `<profile>/app.toml` |
| App icon (full size) | `<profile>/icon.png` |
| App icon (tray copy, ~128px) | `<profile>/tray-icon.png` |
| WebKit data / cache | `<profile>/webkit-data/`, `<profile>/webkit-cache/` (created by Iron) |
| Launcher | `~/.local/share/applications/<app-id>.desktop` |
| Autostart entry (optional) | `~/.config/autostart/<app-id>.desktop` |

The **app id** is `org.blueak.iron.webapp.<slug>` and is used
identically as the GTK application id, the `.desktop` basename,
the `StartupWMClass`, and the icon name, so the shell groups,
raises, and icons the app as its own program.

## Host invocation

```text
iron --app-profile <profile-dir> --app-id <app-id> [--app-hidden] <start-url>
```

- `--app-id` may be omitted; it is then derived from the profile
  directory name.
- `--app-hidden` starts the app without a window (autostart).
  It is honoured only when the tray is live; otherwise the
  window is shown. An installed app never runs unreachable.
- Launching an already-running app raises its window (GTK
  single-instance semantics per app id).

## app.toml

```toml
schema = 1
name = "Excalidraw"
start_url = "https://excalidraw.com/"
icon = "icon.png"        # relative to the profile dir, or absolute
close_to_tray = false    # window close hides to tray instead of quitting
autostart = false        # informational mirror of the autostart entry
force_mobile = false     # present as a mobile browser (mobile user agent)
```

All fields except `name` and `start_url` are optional.

## Host behaviour

- Chromeless standalone window; the app's own page only.
- With `force_mobile`, the web view presents a current
  Android Chrome user agent (set before the first load), so
  the site serves its mobile UI. WebKitGTK exposes no other
  mobile-mode switch; the UA is the mechanism. Per-app: other
  apps keep the desktop UA.
- Persistent, per-app WebKit data: cookies (SQLite-backed),
  storage, and service-worker registrations live under the
  profile directory, isolated from the browser profile and from
  other apps.
- Page notifications are bridged to the desktop notification
  daemon under the app's name and icon; clicking one fires the
  page's notification click and raises the window.
  Notification permission is granted to installed apps; other
  permission requests keep WebKit's default policy.
- `window.open` / `target=_blank` links open in the system
  default browser.
- Keys: Ctrl+R / F5 reload, Alt+Left / Alt+Right navigate,
  Ctrl+W closes the window (to the tray when enabled), Ctrl+Q
  quits the app outright.
- Tray (when `close_to_tray`): a StatusNotifierItem entry with
  the app's icon, name, and Show / Quit actions. The WebView
  stays alive while hidden. If no tray watcher is running, the
  app degrades to a normal window whose close quits.

## The browser-side hook

In normal browsing, `:install-app` hands the current page URL to
`ingot` (spawned detached as `ingot <url>`). If `ingot` is not on
PATH, the user gets a desktop notification saying so. Iron does
nothing else for web apps — creation, editing, and removal are
Ingot's job.
