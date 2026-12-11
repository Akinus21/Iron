# Extension seams (and the line that does not move)

Iron has no extension framework yet. When it gets one — Rhai is
the intended language, following the plugin patterns Anvil
already uses — it should be bindings plus a sandbox over the
interfaces below, not a refactor. This note records which seams
exist, and which parts of Iron are core-only forever. It was
written alongside 1Password autofill, the feature that forced
the question.

## Extension-safe seams that exist today

In `src/host.rs`, deliberately ignorant of credentials,
processes, and the filesystem:

- **Fuzzy picker** — `show_picker(overlay, title, placeholder,
  items, on_pick, on_cancel)` over caller-supplied
  primary/secondary/search strings, with pinned rows. The
  command palette predates it and keeps its own three-column UI;
  new features should use the picker.
- **Native message / confirmation / busy overlays** —
  `show_message`, `show_confirmation` (Cancel is the focused
  default), `show_busy`. Native GTK, so a page can neither spoof
  nor dismiss them.
- **Blocking work bridge** — `spawn_blocking(work, done)` runs
  work off the GTK thread and delivers the result on it. For
  extensions this becomes a capability-gated task runner, never
  raw thread/process access.

In the engine wrappers (`src/engine.rs`, `src/webkit_browser.rs`):

- **JS with a result** — `execute_js_with_result(script, done)`,
  main frame, JSON string by convention, honest error on CEF
  tabs. Plus the older script-message bridges (hints, input
  mode) as the page-to-host message pattern.
- **Current URL** — `get_url()` is the WebView's live committed
  URI. (It used to be a cache that only moved on `load_uri`;
  autofill's origin check is what caught that.)

Not extracted yet, on purpose: command and keybind registration
are still a closed enum (`command.rs`) and a config action match
(`main.rs`). A registry with no second consumer would have been
speculative. The framework pass should add a registration table
beside the enum — name, description, handler — and have the
palette and key dispatch consult it after built-ins, so built-in
commands can never be shadowed by a script.

## Core-only, forever

Never script-reachable, under any capability grant:

- Credential providers, secret fetch, origin checks, and secret
  injection (`autofill.rs`, `autofill_ui.rs`). An extension may
  ask Iron to *offer* a login fill, the way a keybinding does;
  it may never see, move, or choose a credential.
- Arbitrary process spawn. If extensions ever run external
  tools, it is through named, manifest-declared, user-approved
  commands with fixed argv shapes — not a shell.
- Filesystem access outside the extension's own data directory.
- History, cookies, session data, and config writes, except
  through narrow, declared, read-mostly APIs decided case by
  case.

## Intended capability model

Manifest-declared, denied by default, granted by the user per
extension: commands, keybindings, picker, notifications, current
URL/title read, page JS (per-site or on explicit invocation),
own-directory storage, network to declared hosts. A capability
not in the manifest does not exist in the script's scope — the
Rhai engine should simply not register it, rather than register
it and check.

Autofill stays trusted core under this model. That is not a
phase-1 shortcut; it is the design.
