# Iron Browser

A GTK4 keyboard-driven web browser for the [BlueAK Linux](https://github.com/Akinus21/BlueAK) distribution, written in Rust.

[![Build status](https://github.com/Akinus21/Iron/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/Akinus21/Iron/actions/workflows/build.yml)

Iron is a spiritual successor to the [Titanium](https://github.com/antoyo/titanium) browser, rebuilt from scratch on the modern GTK4 stack (GTK4, libadwaita, and WebKit 6.0). It is designed to feel native to the BlueAK/Noctalia desktop — not a port, not an afterthought.

## Installation

```bash
brew install Akinus21/homebrew-tap/iron
```

### BlueAK / Fedora SilverBlue (atomic)

1. Install the binary (e.g. via Homebrew or from the GitHub release)
2. Copy the `.desktop` file into your writable app directory:
   ```bash
   mkdir -p ~/.local/share/applications
   cp /path/to/org.blueak.iron.desktop ~/.local/share/applications/
   ```
3. Register Iron as the system default browser:
   ```bash
   xdg-settings set default-url-scheme-handler https org.blueak.iron.desktop
   ```
   (If you get "exited with code 2", the `.desktop` file isn't visible to xdg — make step 2 was done and run `update-desktop-database ~/.local/share/applications/`)
4. You can now open links with `iron https://example.com` or via xdg-open

## What's different from Titanium?

| Titanium (GTK3) | Iron (GTK4) |
|---|---|
| gtk 0.16, gdk, relm 0.24 | gtk4 0.11, libadwaita 0.9, relm4 (planned) |
| webkit2gtk 1.0 (GTK3 WebKit) | webkit6 0.6 (GTK4 WebKit) |
| mg/minigui for UI chrome | adw::ApplicationWindow + adw::ToolbarView |
| Hardcoded colors | Noctalia theme tokens (no hardcoded hex values) |

## Current status

### Done
- [x] `adw::ApplicationWindow` with `webkit6::WebView` rendering live pages
- [x] Noctalia theme integration (token loading, CSS generation, file-watch live reload)
- [x] WebKit CSS injection (form controls themed, dark/light `color-scheme` hint)
- [x] Keyboard-driven hint mode (`f` key, qutebrowser-style link navigation)
- [x] Enhanced command overlay — three-column layout (commands left, history center, keybindings right), fuzzy filtering, Up/Down navigation for commands and history, Tab/Space to commit selection, Enter to execute raw text
- [x] Keybinding config layer (TOML file at `~/.config/iron/config.toml`)
- [x] Settings overlay with keybinding editor (add/remove bindings, protected defaults, fullscreen overlay like command bar)
- [x] New-window-open command (`:new-window-open URL` / `:nwo URL`)
- [x] xdg-open / default browser handling
- [x] CAC / smart-card access — status check command (`:cac-status`), PKCS#11 readiness detection
- [x] Search engines (`:search`, `:search-add`, `:search-del`, default engine in config)
- [x] Find-in-page (`/` or `:find QUERY` via WebKit `FindController`)
- [x] Duplicate window (`:duplicate` / `Ctrl+d`) — clones current window with same page
- [x] Copy address to clipboard (`:copy-address` / `:cpa`) — copies current URL
- [x] SQLite browsing history — auto-tracked on page load, fuzzy-searchable in overlay, `:history` / `:hist` overlay, `:clear-history` / `:ch`, `:delete-history URL` / `:dh URL`
- [x] Bookmarks — SQLite store, `:bookmark-add` / `:bookmark-del` / `:bookmarks`, included (and boosted) in the `:open` fuzzy matches, optional sync with a self-hosted Linkding instance — see "Bookmarks and Linkding sync" below
- [x] Settings overlay (`:settings` / `:set`) — fullscreen overlay with keybinding editor, no modal window
- [x] 1Password autofill — `:login` / `:totp` / `Ctrl+\`, explicit action only, native picker, origin-checked — see "1Password autofill" below

### ToDo
- [x] Download manager — intercept WebKit downloads, auto-save to XDG_DOWNLOAD_DIR, uniquify filenames, Gio desktop notification, `xdg-open` folder action
- [x] Session management — persistent cookies (SQLite `cookies.sqlite`), third-party cookie blocking, WebKit-native credential storage via libsecret/keyring, `:clear-site-data` / `:csd`, `:clear-cookies` / `:cc`, incognito-ready `NetworkSession`
- [ ] History (SQLite via `rusqlite`, `:history` command)
- [ ] Ad blocker (content-blocking rules)
- [ ] User scripts & user stylesheets
- [ ] Pop-up blocker (blacklist/whitelist)
- [ ] relm4 app architecture
- [ ] Zoom controls (`Ctrl+`/`Ctrl-`/`Ctrl0`)
- [ ] Fullscreen mode (`F11`)
- [ ] Private browsing / incognito mode
- [ ] Flatpak packaging

## Bookmarks and Linkding sync

Bookmarks live in SQLite at `~/.local/share/iron/bookmarks.sqlite`
and are managed from the command palette:

- `:bookmark-add [URL]` / `:ba` — bookmark the current page, or the
  given URL
- `:bookmark-del URL` / `:bd` — remove a bookmark
- `:bookmarks` / `:bm` — list bookmarks (printed to stderr, like
  `:compat-list`)

Bookmarks are part of the `:open` command's fuzzy matching: the
candidate set is history ∪ bookmarks, deduplicated by URL. A
bookmark gets a ranking boost over a plain history hit (it was
saved deliberately) and is marked with a ★ in the result list.

To sync bookmarks with a self-hosted [Linkding](https://github.com/sissbruecker/linkding)
instance, add both settings to `~/.config/iron/config.toml`:

```toml
linkding_url = "https://links.example.com"
linkding_token = "your-api-token"
```

(The token comes from Linkding's Settings → Integrations page.)
With both set, Iron syncs in a background thread at startup and
after every local add/remove. With either missing, bookmarks are
local-only and no network calls are made. A sync failure (instance
down, bad token) is logged and ignored — browsing never depends on
it.

Sync is a union by URL: bookmarks only on the instance are pulled
down, bookmarks only local are pushed up, and for a URL present in
both, the instance's title and tags win — Linkding is the shared
source of truth. One known limitation: deleting a bookmark locally
attempts an immediate remote delete, but if that attempt fails
(e.g. you're offline), the next sync pulls the bookmark back. There
are no deletion tombstones.

## 1Password autofill

WebKitGTK has no WebExtension API, so there is no 1Password
extension to install. Instead Iron talks to the
[1Password CLI](https://developer.1password.com/docs/cli/) (`op`)
directly, and the vault stays 1Password's problem — Iron stores
no credential anywhere.

Setup is one step: install `op` and sign in once in a terminal
(`op signin`), or turn on desktop app integration in the
1Password app so the CLI unlocks with it. Settings shows whether
Iron can find the CLI.

- `:login` (or `Ctrl+\`, 1Password's own shortcut) — pick a login
  in a native fuzzy picker, current site first, and fill this
  page. Username, password, and a one-time code when the page
  asks for one.
- `:totp` — the same picker, one-time code only. The password is
  not even fetched.

The rules, all of them load-bearing: nothing runs on page load and
nothing fills without the explicit command and pick; only item
metadata is ever listed (cached in memory for five minutes), and
the secret for exactly one chosen item is fetched at fill time
and dropped; the page's live committed URI is re-checked after
the picker and again before injection, HTTPS only (plain HTTP
only on loopback); the registrable domain must match a saved URL
or you confirm a warning naming both sites; main frame only, so
logins inside embedded frames are not filled yet; forms are never
auto-submitted. Multi-step logins work by running `:login` again
on the password page. Saving new logins, split one-digit code
boxes, CEF tabs, and passkeys are not in phase 1.

Config: `onepassword_enabled` (default true) and
`onepassword_op_path` (blank = `op` on PATH) in `config.toml`,
both also in Settings. The `login` and `totp` actions can be
rebound like any other binding. Autofill is trusted core and
will never be extension-reachable — see `docs/extensions-seams.md`.

## Chromium fallback for sites WebKit can't handle

Some sites simply don't work in WebKit. Domains listed in
`~/.config/iron/cef_domains.toml` (default: `claude.ai`) are Iron's
Chromium-engine list, managed from the command palette:

- `:chromium-add DOMAIN` / `:chromium-del DOMAIN` / `:chromium-list`
- `:open-chromium [URL]` — open a URL (or the current page) in Chromium now

What happens for a listed domain depends on the build. A build with
`--features cef` renders the page in-process with the CEF engine.
Release builds (CI/Homebrew) are built without CEF, so instead the
URL is handed off to an external Chromium-family browser (Chromium,
Chrome, Brave, or Edge — whichever is on PATH) and Iron stays on the
current page. The handoff applies everywhere: opening a window,
`:open`, `:search`, and in-page navigation (link clicks, form posts,
redirects) are all intercepted.

The older `:compat-add` list is separate: those domains are punted
to the system default browser via `xdg-open`.

## Theming

Iron targets [Noctalia](https://github.com/Akinus21/noctalia), BlueAK's GTK4/adwaita theme system. All UI widgets use standard GTK4 widget classes and adwaita CSS conventions so Noctalia's color scheme cascades automatically. **No hardcoded hex values anywhere.**

On startup, Iron loads `~/.config/noctalia/colors.json`, maps the tokens to GTK CSS variables, and injects a CSS provider. A file watcher (inotify) picks up theme changes live.

## Building

GitHub Actions handles all building automatically. The CI workflow builds the binary on `ubuntu-latest`, creates versioned GitHub releases, and updates the homebrew tap.

If you need to verify code changes locally without building:
1. Review the code logic manually
2. Check for syntax errors by reading the files
3. Push to GitHub and wait for the CI results

## Inspiration

Iron is inspired by [Titanium](https://github.com/antoyo/titanium), [qutebrowser](https://www.qutebrowser.org/), and Vimperator.

## License

[MIT](LICENSE)
