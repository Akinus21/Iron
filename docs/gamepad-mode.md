# Iron Gamepad Mode — design

Status: v1 implemented (this document ships with the code);
gamepad overlay navigation added 2026-12-29 (see "Iron's own
surfaces").
Requested by Gabriel, 2026-12-28. Motivating failure: the Niello
Handheld shortcut mapping let the pad *invoke* hints, but hints still
rendered as keyboard letters and demanded letter keypresses to
follow. A console feature that requires a keyboard is not a console
feature. Gamepad mode is Iron itself changing behaviour, not another
layer of keystroke emulation on top of it.

Hint model corrected by Gabriel the same day, in his words: "The
hints shouldn't be stepped through, they should be button
combinations, just like keyboard mode, except the button
combinations apply to the gamepad. For example, instead of a hint
saying 'sa', it might say 'ba'. sa would be the keys that I would
type to follow that link, whereas ba would be the buttons I hit to
follow that link." Examples he gave: `RBa`, `LBy`, `RTx`, `UPb`,
`abxy`, `axRBUP`. An earlier step-through/cycling design was built
and then replaced by this model before it was ever used with the
pad; nothing of it remains.

## The platform contract

On the handheld, the pad reaches applications as ordinary keyboard
and mouse events, translated by InputPlumber/Tongs. There is no
raw-gamepad API in the stack that an application can consume.
Gamepad mode therefore does **not** read a controller. It changes
how Iron *interprets and presents* the key events it already
receives: hint labels are written in a gamepad alphabet, and the
key events the pad sends are translated back into that alphabet.

If a real gamepad input path ever lands in the stack, the label and
matching model below carries over unchanged; only the translation
table's source would move. That is future work, noted here so
nobody builds on a path that does not exist today.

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
where gamepad mode must never interfere with keyboard/mouse use,
and a heuristic that guesses wrong on the desktop is worse than a
switch that is simply off. On the handheld the config field is set
once; the mode is then always on for that installation — there is
no per-session entry/exit gesture, because the pad is the primary
input device there, not a guest. The mode indicator badge shows
`-- GAMEPAD --` (bottom-right, same widget as `-- INSERT --`;
insert mode takes precedence while active).

What the switch changes: hint labels and hint input, and —
since the overlay work that followed v1 — how Iron's own
overlays (command palette, settings, history, find bar) answer
the pad's navigation keys; see "Iron's own surfaces" below.
Everything else — bindings, insert mode, page behaviour —
behaves identically, so a physical keyboard plugged into the
handheld still works exactly as on the desktop (with one
exception: while gamepad hints are up, letter keys are
swallowed rather than treated as hint input, because the
session's alphabet is buttons; Escape/Backspace/Enter keep
their keyboard hint meanings).

## The button alphabet

Hint input happens with the pad in the Tongs **Iron layer**
(`niello-keys` profile — the layer whose A button is the hint
binding itself). The translation table below was read from the
live profile on Gabriel's Ally on 2026-12-28 and is the ground
truth hint correctness depends on; it is also encoded, with the
profile as its citation, in `gamepad::token_for_key`:

| Button | Profile sends | Iron receives | Token |
|--------|---------------|---------------|-------|
| A | Ctrl+F | `f` + Ctrl | `a` |
| B | `/` | `slash` | `b` |
| X | Ctrl+R | `r` + Ctrl | `x` |
| Y | Shift+`;` | `colon` + Shift | `y` |
| LB | Ctrl+D | `d` + Ctrl | `LB` |
| RB | Ctrl+N | `n` + Ctrl | `RB` |
| LT | Ctrl+`\` | `\` + Ctrl | `LT` |
| RT | Ctrl+I | `i` + Ctrl | `RT` |
| D-pad Up | PageUp | `pageup` | `UP` |
| D-pad Down | PageDown | `pagedown` | `DOWN` |
| D-pad Left | Alt+Left | `left` + Alt | `LEFT` |
| D-pad Right | Alt+Right | `right` + Alt | `RIGHT` |

Modifier matching is exact, the same rule config bindings use: a
Ctrl+Shift+F is not the A button. Buttons whose profile targets
are dbus actions (Guide, View, Menu, L3) never reach Iron as key
events, so they cannot be tokens; stick directions send scroll and
tab keys and are not tokens either. R3 sends Ctrl+Comma — not a
token, but a key Iron receives, so it has a job (see Commit).

The alphabet, in label-assignment order (`gamepad::TOKENS`):

```
a  b  x  y  LB  RB  LT  RT  UP  DOWN  LEFT  RIGHT
```

Face buttons lowercase, the rest spelled as the pad names them —
Gabriel's spellings. The set is **prefix-free**: no token is a
prefix of another (the one-character tokens are a/b/x/y; every
multi-character token starts with L, R, U, or D). That is what
makes concatenated labels unambiguous — `RBa` can only be RB+a,
never R+B+a, because R and B are not tokens. A test tokenizes
every generated label back to its buttons to keep this true.

## Labels and prefix matching

Labels are generated exactly the way keyboard mode generates its
letter labels, with tokens in place of characters
(`gamepad::gamepad_labels`, mirrored by `gamepadLabels` in the
hint JS — the two must agree, and Rust tests pin the scheme):

- every 1-token label first, in alphabet order;
- then every 2-token label, earlier positions varying slowest
  (`aa`, `ab`, `ax`, …, `aRIGHT`, `ba`, …);
- then 3-token, then 4-token.

Label length therefore scales with the number of targets on the
page, as Gabriel specified ("few targets → short labels, many
targets → 3–4 token labels"): 1 token covers 12 targets, 2 cover
156, 3 cover 1,884, 4 cover 22,620. (Keyboard mode's 13 characters
cap out at 182 labels; pages with more targets than labels simply
leave the overflow unhinted, in both modes.)

Matching is keyboard mode's matching, unchanged — the same JS
filter and commit code serves both alphabets, because a token
sequence's concatenation is matched as a prefix string against
the concatenated labels, and prefix-freedom makes string-prefix
and token-prefix the same relation:

- Each button press appends its token and narrows the visible
  badges to labels starting with the entered sequence.
- When exactly one candidate remains, it is followed immediately
  (the filter's single-match auto-click).
- **Commit** (Enter on a keyboard; **R3** on the pad — Ctrl+Comma,
  see the table note) follows the hint whose label the entered
  sequence *exactly* equals. This matters for short labels that
  prefix longer ones: with 20 targets, `a` is a complete label
  and also the start of `aa`, `ab`, … — narrowing alone can never
  fire it, exactly as in keyboard mode, where Enter exists for
  the same reason.
- **Backspace** unwinds one whole token (base-profile X sends
  Backspace, as does a keyboard).
- **Escape cancels**, removing the hints and following nothing
  (base-profile B sends Escape; on the pad that is: tap L3 to
  leave the Iron layer, then B. A keyboard's Esc works anywhere.)
- Any other key is swallowed with no effect. Modifier-only
  presses (the pad's chords arrive as staggered key events, so
  Iron sees the Ctrl press before the F) are among them.

Feedback while entering a sequence is the narrowing badge set
plus an on-page readout at the bottom of the viewport showing the
tokens entered so far, spaced for readability (`RB a`). There is
no selection cursor and no stepping; the readout and the badges
are the whole interface, mirroring what keyboard mode shows (the
typed prefix, visible through its narrowing effect).

Badges track their elements while a session lives (both modes —
the module is shared). A badge is placed from the element's
`getBoundingClientRect()` at activation, but a real page keeps
moving afterwards: images and fonts land late, lazy content
pushes rows around, and scrolling moves everything. Before
tracking existed, a badge stayed at its activation coordinates
while its click still went to the assigned element, so after any
shift the code shown on one element followed another — the
December 2026 "hints click the wrong places" report, reproduced
on-device with a page whose layout shifted after activation
(the badge read on link S01 fetched S09's target). The hint
module now repositions badges from live rects on scroll and
resize and on a 250 ms timer during the session, and an element
that is off-viewport, collapsed, or detached stops being
matchable until it is on screen again. The reposition refresh
never follows anything by itself: only a keypress-driven filter
or a commit can click.

## The Ctrl+I ruling

Ctrl+I is three different inputs wearing one key event: the
keyboard's insert-mode key, the pad's RT button in the Iron
layer, and — while an Iron overlay is open — a Confirm button.
One function decides which, in this order
(`overlay_nav::route_ctrl_i`, unit-tested):

| Context | Ctrl+I means |
|---------|--------------|
| gamepad mode off | its ordinary meaning, always |
| a hint session is active | the `RT` hint token |
| an Iron overlay is open (palette, settings, history) | that overlay's Confirm |
| anywhere else | its ordinary meaning (insert mode) |

The ordering is the safety argument: the overlay check sits
ahead of ordinary binding dispatch, mirroring where the hints
branch already sits, and it is safe because an overlay holds
keyboard focus while it is open — the webview (and therefore
insert mode and hint sessions) is never the target then, so no
input is stolen from anything that was using it.

## Focus model

Hints *are* Iron's focus model for page content, in both modes.
Outside hint mode nothing changes: navigation keys keep their
existing meanings, Tab falls through to the page, insert mode is
still Ctrl+I / a trusted click (subject to the ruling above),
and text entry on the handheld is the on-screen keyboard's job
(wvkbd, View button), not Iron's.

## Iron's own surfaces

v1 left these to the OSK and pointer. Gabriel's ruling
(2026-12-29) is that everything must be completely
gamepad-friendly on the handheld, so the overlays now have
first-class pad navigation. Everything in this section is
gated on gamepad mode; with it off, every surface behaves
exactly as it did before.

The pad's inputs in the Iron layer, for reference: the **left
stick** sends Home/End (up/down) and Ctrl+Tab /
Ctrl+Shift+Tab (left/right); the **D-pad** sends PageUp /
PageDown; **RT** sends Ctrl+I; **B** sends an unmodified `/`.
Overlay navigation therefore listens for the arrow keys (a
physical keyboard) *and* Home/End *and* PageUp/PageDown as
"move the highlight". The stick's horizontal pair
(Ctrl+Tab / Ctrl+Shift+Tab) and the Left/Right arrows move
between the palette's columns while its entry is empty —
with text present they stay the entry's cursor keys (see
the palette section).

Shared rules, implemented once in `src/overlay_nav.rs`:

- **Highlight.** One highlighted row/stop at a time, shown
  with the `.gamepad-nav-highlight` style (accent-tinted
  background, thick accent left bar, bold — the hint-badge
  technique) from Iron's own chrome CSS. In the palette it is
  applied in addition to the existing `command-selected`
  class. Moving the highlight scrolls it into view; before
  this, a selection could walk off-screen in long lists.
- **Motion never changes a value.** Stick/D-pad/arrows only
  move the highlight (wraparound in both directions). Only
  Confirm acts.
- **Confirm is the click.** On a switch it flips it (the
  existing change handler saves the config); on a dropdown it
  cycles the value (see Settings — the popover never opens on
  the gamepad path); on a button it activates it; on a text
  entry it enters the text sub-state below.

### Command palette

The palette's three columns — Commands, History (the middle
column: history∪bookmark candidates for the `open` family),
Keybindings — already had Up/Down selection per column. In
gamepad mode:

- **RT Confirm is state-aware.** On a URL-family command
  (`open`, `new-window-open`, …) it populates `name ` and the
  highlight advances into the History column. (Advancing is
  a gamepad-path behaviour: the palette's column logic keys
  off the entry cursor, which a programmatic populate leaves
  stale, so the RT path re-evaluates it after populating.
  Enter's legacy populate does not — typed input never hits
  the difference, because typing the space moves the cursor
  first.) On a command that takes a text
  argument (`find`, `search`, …) it populates `name ` and
  leaves the entry focused for OSK typing. On a no-argument
  command (`reload`, `settings`, …) it executes immediately.
  On a History item it populates **and executes in the same
  press** — the intended flow is command → RT → item → RT →
  done, no third press. Enter keeps its legacy
  populate-then-execute semantics in both modes. The
  palette's footer hint names the pad keys in gamepad mode
  ("RT confirm · B back").
- **Back is a ladder**, one step per press, shared by Esc and
  B: History column → back to the Commands column (entry back
  to the bare command word, command selection restored);
  Commands column with a selection → deselect; filter text
  present → clear it; otherwise → close. One documented
  trade-off: B is the unmodified `/` key, and a slash typed
  while the cursor sits in argument territory with no
  navigation engaged is treated as text, not Back — URLs
  contain slashes, and that is where they get typed. In
  command territory (or with a selection engaged) `/` is
  Back. Esc is never text, so Esc always steps the ladder.
- **The first keypress is never blind.** The palette opens
  with the first command already highlighted, and switching
  columns seeds the target column's highlight on its first
  row when none is engaged.
- **Lateral movement.** Left/Right (and the stick's
  Ctrl+Tab / Ctrl+Shift+Tab) switch between the Commands and
  History columns — but only while the entry is empty. With
  text present those keys are the entry's cursor/editing
  keys and are left alone. (The Dec 29 audit found the only
  zero-typing route into the History column was Confirm on
  `open`, which nobody would discover.)
- **The middle column is deduplicated.** Candidates that
  share a title and a host collapse to their best-ranked
  row, so an auth flow's thicket of near-identical sign-in
  URLs ("Sign in – Google Accounts" × N) can't crowd out
  real pages. Bookmarks and untitled rows are never
  collapsed.
- **`bookmarks` is a surface, not a printout.** Executing
  the `bookmarks` command flips the palette into bookmarks
  mode: the middle column lists bookmarks alone (★-marked),
  the first is highlighted, and RT/Enter on a row opens it
  through the ordinary History-column path. Typing a
  different command (or closing the palette) leaves the
  mode. (There is no `open-bookmark` command; this is the
  flow that replaced the one earlier drafts described.)
- **`bookmark-add` confirms once, and says so.** Its
  argument is optional — the bare form bookmarks the current
  page — so RT on it executes immediately instead of
  populating for a second confirm. Enter keeps the legacy
  populate, so an explicit URL argument is still typeable.
  Add and delete both confirm on screen with a transient
  status line ("Bookmarked …" / "Bookmark removed: …");
  before, they printed to stderr and the user saw nothing.

### Settings

The settings overlay is one scrolling column. Gamepad
navigation walks an ordered stop list collected from the
built rows — Window Sleep switch → Color Scheme dropdown →
Home Page entry + Save → Search Engine dropdown → Linkding
URL entry → Linkding token entry + Save → 1Password switch →
op-path entry + Save → Gamepad Mode switch → each keybinding
row's Remove button → the Add-Binding entries + Add button.
The list is re-collected whenever keybinding rows are
rebuilt, so Remove/Add stay navigable.

- Stick/D-pad/arrows move the highlight; RT Confirm acts per
  the shared rules, and Enter is Confirm too in row
  navigation (A on the pad — it previously did nothing here).
  On a dropdown, Confirm **cycles the value forward** instead
  of opening the popover, and Left/Right (or the stick's
  Ctrl+Tab / Ctrl+Shift+Tab) cycle it backward and forward
  while the dropdown stop is highlighted. Cycling sets the
  selection directly, which persists through the same
  selected-item-notify a popover pick would fire. The popover
  itself is never opened on the gamepad path: two generations
  of programmatic opens (`widget.activate()`, then
  `GtkPopover::popup()` on the dropdown's popover child)
  silently failed to present on this GTK/niri stack — the
  popover reported visible but never mapped — and only a
  genuine pointer click presents it, which the pad cannot
  produce reliably (device proofs, Dec 29–30, 2026). A mouse
  user's click on a dropdown still opens the real popover;
  none of this path is consulted outside gamepad mode. The
  settings footer names the adjust keys in gamepad mode.
- The Linkding section states its state plainly: with the
  URL or the token empty it reads "Not configured —
  bookmarks are stored locally only", because the sync
  itself no-ops silently in that state and the section used
  to imply it was one field away.
- **Text sub-state.** Confirm on an entry gives it real GTK
  focus, so the OSK types into it normally. Confirm again, or
  Back, leaves the sub-state (focus returns to the overlay;
  the entry keeps the highlight). The window handler consults
  this state before its Settings-Escape branch may close the
  overlay, and inside the sub-state a slash is text, never
  Back.

### Find bar

The find entry now carries its own key controller. Escape
closes find from the entry in all modes (previously the
window-level find shortcuts sat behind the webview focus
gate, so Escape was dead while typing in find). In gamepad
mode, stick-up/D-pad-up/Up is previous match, stick-down/
D-pad-down/Down is next match, and RT is next match. Slash is
**not** repurposed here — it is a legitimate find character.
The window-level n/p shortcuts still only apply while the
webview holds focus — pre-existing behaviour, unchanged.

### History overlay

Previously pure display. It now has the same highlight
model: stick/D-pad/arrows move, RT or Enter loads the
highlighted URL and closes, Escape closes.

### The OSK stays out of Iron's overlays

Opening the palette, settings, or the find bar used to
auto-show the on-screen keyboard over the overlay (their
entries claim text input), and while the OSK is up it
captures the pad — stick steps keys, RT types a letter —
until View dismisses it. Nothing on screen said so (Dec 29
audit). Now, while one of those overlays is open, Iron
keeps a marker file per surface in `$XDG_RUNTIME_DIR`
(`iron-overlay-palette` / `-settings` / `-find`, see
`src/overlay_marker.rs`), and Tongs' input-method bridge
suppresses auto-show for Iron while any marker exists: the
overlay owns the pad. Entering a settings field's text
sub-state releases the settings marker first, so typing
there still brings the OSK up; leaving the sub-state
restores it. The overlays' footers also name the manual
escape: "View dismisses the keyboard". The 1Password
picker is deliberately unmarked — typing the vault
password on the OSK is its intended input path — and the
history overlay needs no marker (it has no text entry).

### Deliberately excluded

- The **1Password picker** (autofill) has no gamepad
  navigation. It is a security-sensitive, explicit-action
  surface; it stays pointer/OSK-driven by design.
- **Downloads** has no overlay at all (results print to
  stderr), so there is nothing to navigate.

## Explicitly out of scope for v1

- Step-through/cycling hint selection — explicitly rejected by
  Gabriel in favour of this model (see the correction note at the
  top).
- Tokens for buttons that don't reach Iron as keys (Guide, View,
  Menu, L3, stick directions). If the niello-keys profile changes
  what a button sends, `gamepad::token_for_key` and the table
  above must change with it — they are a matched pair.
- A gamepad-specific focus ring outside hint mode.
- Raw gamepad input (no such path exists in the stack — see the
  platform contract above).
- Per-page or per-window mode toggling; the switch is
  per-installation by design.
- CEF-engine parity: hints are WebKit-only in Iron today
  (see engine.rs), so gamepad hints are too.
