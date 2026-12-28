# Iron Gamepad Mode — design

Status: v1 implemented (this document ships with the code).
Requested by Gabriel, 2026-12-28. Motivating failure: the Niello
Handheld shortcut mapping let the pad *invoke* hints, but hints still
rendered as keyboard letters and demanded letter keypresses to
follow. A console feature that requires a keyboard is not a console
feature. Gamepad mode is Iron itself changing behaviour, not another
layer of keystroke emulation on top of it.

## The platform contract

On the handheld, the pad reaches applications as ordinary keyboard
and mouse events, translated by InputPlumber/Tongs (the Tongs shell
profile maps buttons to keys: A = Enter, B = Escape, stick/D-pad =
arrows in the Iron layer, and so on). There is no raw-gamepad API in
the stack that an application can consume. Gamepad mode therefore
does **not** read a controller. It changes how Iron *interprets and
presents* the key events it already receives:

- hint selection is by navigation keys, never by typing letters;
- the current hint target is highlighted strongly enough to read
  across a room;
- Iron's mode key handling follows button semantics (confirm /
  cancel / step) instead of vim-style letter filtering.

If a real gamepad input path ever lands in the stack (InputPlumber
exposing a virtual device Iron could read distinctly, say), the
presentation and state model below carries over unchanged; only the
key classification source would move. That is future work, noted
here so nobody builds on a path that does not exist today.

## Entry and exit

Gamepad mode is a per-installation behaviour switch, resolved in
this order (`crate::gamepad::resolve_gamepad_mode`):

1. `IRON_GAMEPAD_MODE` environment variable, when set to a
   recognised value (`1/true/on/yes` → on, `0/false/off/no` → off).
   Unrecognised values are ignored, not guessed at.
2. `gamepad_mode = true` in `~/.config/iron/config.toml`
   (default: `false`). Also toggleable from the Settings overlay
   (Settings → Gamepad Mode), which writes the same field.

There is no auto-detection: Iron also runs on Gabriel's desktop,
where gamepad mode must never interfere with keyboard/mouse use, and
a heuristic that guesses wrong on the desktop is worse than a switch
that is simply off. On the handheld the config field is set once;
the mode is then always on for that installation — there is no
per-session entry/exit gesture, because the pad is the primary
input device there, not a guest. The mode indicator badge shows
`-- GAMEPAD --` (bottom-right, same widget as `-- INSERT --`;
insert mode takes precedence while active).

What the switch changes is deliberately narrow: hint-mode key
handling and hint presentation. Everything else — bindings,
insert mode, find, the command palette — behaves identically, so a
physical keyboard plugged into the handheld still works exactly as
on the desktop (letters in hint mode are *ignored*, not remapped;
see below).

## Hint navigation model (the v1 deliverable)

In gamepad mode, activating hints (Ctrl+F by default) changes three
things versus keyboard hint mode:

1. **Badges show position numbers, not letters.** Each hint badge
   displays its 1-based ordinal among the visible hints. The number
   is informational (it tells the user where they are in the set);
   it is never typed.
2. **A selection exists from the first moment.** The first visible
   hint is auto-selected on activation. The selected hint is
   unmistakable: lime badge (`#A8E000` on `#0C070D`, Purple Haze),
   scaled up, and its *target element* gets a lime outline — the
   user sees which link will be followed, not just which badge is
   lit.
3. **Keys are classified, not filtered**
   (`crate::gamepad::classify_hint_key`):
   - Down / Right / Tab → next hint (wraps from last to first)
   - Up / Left / Shift+Tab → previous hint (wraps from first to last)
   - Return / KP Enter → follow the selected hint
   - Escape → cancel, hints removed, nothing followed
   - **Every other key is swallowed with no effect.** Letter keys in
     particular never build a filter prefix. There is no typed
     state in gamepad hint mode at all: no prefix, no Backspace
     editing (Backspace is swallowed like any other key).

Selection state lives in Rust (`hints::HintNav`: visible count +
selected index, with wrap-around), not in the page. On activation
Rust asks the page for the visible hint count
(`__iron_hints_visible_count()` via `execute_js_with_result`) and
then drives the page renderer with absolute selections
(`__iron_hints_select_index(i)`). The page-side selection styling
follows; it does not decide. This keeps the cycling order and
wrap-around unit-testable in Rust, where the rest of Iron's mode
logic is tested, instead of only in injected JS.

Commit follows the existing JS commit path (selected hint → click →
the page reports completion through the hint bridge, clearing
Rust-side state). Cancel is the existing deactivate path. Both are
the same exits keyboard hint mode already had; only the road to
them changed.

If the count query fails or has not landed yet (page without the
injected module, an engine without JS results), navigation falls
back to the legacy page-side select-next/previous functions, which
wrap identically. The mode degrades to "works like before" rather
than trapping the user.

## Focus model

Hints *are* Iron's focus model for page content, and v1 keeps that:
there is no separate gamepad focus ring for arbitrary page elements.
Outside hint mode, navigation keys keep their existing meanings
(scroll bindings, Alt+Left/Right history, Tab falls through to the
page as on desktop). Insert mode is unchanged — entering a text
field is still Ctrl+I / a trusted click, and on the handheld text
entry itself is the on-screen keyboard's job (wvkbd, View button),
not Iron's.

## Iron's own surfaces

- **Command palette** (`:` / Shift+Colon): a GTK overlay whose
  entry holds focus; the window key controller steps aside for
  Iron's own widgets by design. Arrow keys and Enter already work
  there through GTK. Typing a command on the handheld is OSK work.
  No gamepad-specific changes in v1.
- **Settings overlay**: GTK widgets, Tab/arrow navigation via GTK,
  Escape closes (window-level handler). The Gamepad Mode switch
  itself lives here. No gamepad-specific changes in v1 beyond that.
- **Find**: the find entry holds focus while open, so queries are
  typed (OSK on the handheld) and Enter advances through matches
  via the entry's activate signal. The window-level n/p shortcuts
  only apply while the webview holds focus — pre-existing behaviour,
  unchanged by gamepad mode, recorded here so it isn't mistaken
  for a gamepad-mode gap later.

## Explicitly out of scope for v1

- Spatial/directional hint navigation (jump to the hint *above* the
  current one rather than the next in DOM order). Sequential
  stepping is the console model Gabriel asked for; spatial nav is a
  v2 candidate once stepping has been lived with.
- A gamepad-specific focus ring outside hint mode.
- Raw gamepad input (no such path exists in the stack — see the
  platform contract above).
- Per-page or per-window mode toggling; the switch is
  per-installation by design.
- CEF-engine parity: hints are WebKit-only in Iron today
  (see engine.rs), so gamepad hints are too.
