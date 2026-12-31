//! Pure navigation logic for gamepad-mode overlay navigation —
//! the command palette, the settings overlay, the find bar, and
//! the history overlay. See docs/gamepad-mode.md for the design.
//!
//! The pad reaches Iron as ordinary key events (see gamepad.rs),
//! so "gamepad navigation" is Iron interpreting those events
//! against its own UI state: a highlight that moves with Up/Down
//! (the left stick in the base profile), a confirm key (RT in the
//! Iron layer, which sends Ctrl+I) whose meaning Iron's state
//! decides, and a Back key (B in the Iron layer, which sends an
//! unmodified slash; Escape on a keyboard) that steps out one
//! level at a time instead of only slamming the overlay shut.
//!
//! Everything in this module is a pure function or a small state
//! machine with no GTK in it, so the decisions are unit-testable
//! the way gamepad.rs's token logic is; the GTK code in main.rs /
//! settings.rs / find.rs only applies the outcomes.

/// Which column of the command palette is active. The palette has
/// three visual columns, but only two are navigable: Commands
/// (left) and History (centre — the `open` family's candidates).
/// Keybindings (right) is a static reference list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Command,
    History,
}

/// How a palette command consumes its argument, which decides
/// what Confirm does on it (see `confirm_outcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// Takes a URL argument (`open` and family): Confirm populates
    /// `"name "` and the palette's changed-handler flips the
    /// active column to History — the highlight advances into the
    /// middle column.
    Url,
    /// Takes a free-text argument (`search`, `find`, the *-add /
    /// *-del family): Confirm populates `"name "` and leaves the
    /// entry focused so the argument can be typed (OSK on the
    /// handheld).
    TextArg,
    /// Takes an OPTIONAL argument (`bookmark-add`): Confirm
    /// executes the bare command immediately — its no-argument
    /// form acts on the current page, which is the flow the pad
    /// user means (the Dec 29 audit: bookmarking took two
    /// confirms and said nothing). Enter keeps its legacy
    /// populate semantics, so typing an explicit argument stays
    /// one Enter away; only the RT path changes.
    OptionalArg,
    /// Takes no argument (`back`, `reload`, `settings`, …):
    /// Confirm executes it immediately.
    NoArg,
}

/// Commands whose argument is free text rather than a URL picked
/// from the History column. Canonical names as they appear in the
/// palette's command list (aliases never appear there, but the
/// *-del / delete-history forms are included so the table stays
/// correct if the list grows them).
const TEXT_ARG_COMMANDS: [&str; 11] = [
    "search",
    "search-add",
    "search-del",
    "find",
    "delete-history",
    "bookmark-del",
    "compat-add",
    "compat-del",
    "chromium-add",
    "chromium-del",
    "open-chromium",
];

/// Commands whose argument is optional: the bare form is a
/// complete action on the current page. `bookmark-del` is NOT
/// one — it has no no-argument form (its parser rejects a
/// missing URL), so it stays a text-arg command.
const OPTIONAL_ARG_COMMANDS: [&str; 1] = ["bookmark-add"];

/// Classify a palette command by how it takes its argument. URL
/// commands defer to `command::is_url_command`, the same table
/// the palette's existing populate logic uses.
pub fn command_kind(name: &str) -> CommandKind {
    if crate::command::is_url_command(name) {
        CommandKind::Url
    } else if OPTIONAL_ARG_COMMANDS.contains(&name) {
        CommandKind::OptionalArg
    } else if TEXT_ARG_COMMANDS.contains(&name) {
        CommandKind::TextArg
    } else {
        CommandKind::NoArg
    }
}

/// What Confirm (RT / Ctrl+I in gamepad mode) does in the
/// palette. Enter is deliberately NOT routed through here: it
/// keeps its legacy populate-then-execute semantics in both
/// modes, so the A button (base profile) and physical keyboards
/// behave exactly as they always have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmOutcome {
    /// Put `"name "` in the entry and stop there: for a URL
    /// command the active column flips to History; for a text-arg
    /// command the entry stays focused for typing.
    Populate,
    /// Put `"cmd url"` in the entry and execute it in the same
    /// press — Gabriel's flow: scroll to command → RT → scroll to
    /// item → RT → done.
    PopulateAndExecute,
    /// Put the bare command name in the entry and execute it.
    Execute,
    /// No navigation selection to confirm; the press is not the
    /// palette's to consume.
    None,
}

/// Decide Confirm's outcome from the active column, the selected
/// command's kind, and whether a selection is actually engaged
/// (`navigated` — the palette's existing per-column flag plus a
/// live selection index). Without an engaged selection there is
/// nothing to confirm, whatever the column.
pub fn confirm_outcome(column: Column, kind: CommandKind, navigated: bool) -> ConfirmOutcome {
    if !navigated {
        return ConfirmOutcome::None;
    }
    match column {
        Column::History => ConfirmOutcome::PopulateAndExecute,
        Column::Command => match kind {
            CommandKind::Url | CommandKind::TextArg => ConfirmOutcome::Populate,
            CommandKind::NoArg | CommandKind::OptionalArg => ConfirmOutcome::Execute,
        },
    }
}

/// The palette state the Back ladder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackContext {
    /// The active column.
    pub column: Column,
    /// A selection is engaged in the active column.
    pub navigated: bool,
    /// The entry holds filter text (in the Command column: any
    /// text at all — a partial command name is the filter).
    pub has_filter: bool,
    /// The cursor sits past the first space: the user is in
    /// argument territory (typing a URL or a query), where a
    /// slash is text, not a button.
    pub in_argument: bool,
}

/// One step of the Back ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackStep {
    /// History column → back to the Command column: entry text
    /// returns to the bare command word and its selection is
    /// restored.
    ToCommandColumn,
    /// Drop the engaged selection, stay in the column.
    Deselect,
    /// Clear the entry's filter text (which rebuilds the full
    /// command list).
    ClearFilter,
    /// Nothing left to step back through: close the overlay.
    Close,
    /// Not a Back press at all: the key is text input (a slash
    /// inside a URL or query being typed).
    TypeText,
}

/// The Back ladder, in order. Escape always climbs it. The slash
/// key (the Iron layer's B button) climbs it too, with one
/// exception: in argument territory with no navigation engaged,
/// a slash is text — OSK-typed `/` inside a URL argument must
/// keep working. That is the model's one accepted trade-off, and
/// it is why the check runs before the ladder: with navigation
/// engaged, B steps back even from argument territory.
pub fn back_step(ctx: &BackContext, is_escape: bool) -> BackStep {
    if !is_escape && ctx.in_argument && !ctx.navigated {
        return BackStep::TypeText;
    }
    match ctx.column {
        Column::History => BackStep::ToCommandColumn,
        Column::Command => {
            if ctx.navigated {
                BackStep::Deselect
            } else if ctx.has_filter {
                BackStep::ClearFilter
            } else {
                BackStep::Close
            }
        }
    }
}

/// Where a lateral keypress (Left/Right arrows, or the left
/// stick's horizontal pair — Ctrl+Tab / Ctrl+Shift+Tab in the
/// Iron layer) moves the palette's active column, if anywhere.
///
/// The Dec 29 audit: from a cold palette there was NO lateral
/// route into the History column — the only zero-typing path
/// was Confirm on `open`, which nobody would discover. Lateral
/// movement is therefore a first-class route, but only while
/// the entry is EMPTY: with text present, Left/Right are the
/// entry's cursor keys (and Ctrl+Tab is argument editing
/// territory), and stealing them would break typing. An empty
/// entry has no cursor to move, so the keys are free to mean
/// "the other column". Returns the column to activate, or None
/// to leave the key alone.
pub fn lateral_target(column: Column, entry_empty: bool, right: bool) -> Option<Column> {
    if !entry_empty {
        return None;
    }
    match (column, right) {
        (Column::Command, true) => Some(Column::History),
        (Column::History, false) => Some(Column::Command),
        _ => None,
    }
}

/// What a Ctrl+I keypress means. In the Iron layer RT sends
/// Ctrl+I, which is also Iron's insert-mode binding and the RT
/// hint token — three potential meanings for one key event,
/// resolved by Iron's UI state so exactly one applies at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtrlIRoute {
    /// A hint token (RT) in an active gamepad hint session.
    HintToken,
    /// Confirm in an open overlay (palette or settings).
    OverlayConfirm,
    /// Neither: the key keeps its pre-gamepad meaning (the
    /// insert-mode binding's dispatch, or an entry's own
    /// handling in the palette).
    Default,
}

/// The confirm-key ruling, as one function every call site
/// shares: gamepad mode off → always `Default` (no behaviour
/// change anywhere). Gamepad on: an active hint session claims
/// the key first — hints are checked ahead of overlay state
/// because a hint session is the more transient surface, and in
/// practice the two never coexist (the palette cannot open while
/// hints are up). Otherwise an open overlay claims it as
/// Confirm. Otherwise it falls through to its existing meaning.
pub fn route_ctrl_i(gamepad_on: bool, hints_active: bool, overlay_open: bool) -> CtrlIRoute {
    if !gamepad_on {
        return CtrlIRoute::Default;
    }
    if hints_active {
        return CtrlIRoute::HintToken;
    }
    if overlay_open {
        return CtrlIRoute::OverlayConfirm;
    }
    CtrlIRoute::Default
}

/// A wraparound selection over a list of `len` rows: the
/// selection model the palette's columns conceptually use and
/// the settings stop list and history overlay use literally.
/// Starts unselected; the first Down selects row 0 and the
/// first Up selects the last row, matching the palette's
/// existing -1-based behaviour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnNav {
    len: usize,
    selected: Option<usize>,
}

impl ColumnNav {
    pub fn new(len: usize) -> Self {
        ColumnNav { len, selected: None }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Move the selection down one row, wrapping at the end.
    /// From no selection, selects the first row.
    pub fn move_down(&mut self) -> Option<usize> {
        if self.len == 0 {
            self.selected = None;
            return None;
        }
        let next = match self.selected {
            None => 0,
            Some(i) => (i + 1) % self.len,
        };
        self.selected = Some(next);
        self.selected
    }

    /// Move the selection up one row, wrapping at the start.
    /// From no selection, selects the last row.
    pub fn move_up(&mut self) -> Option<usize> {
        if self.len == 0 {
            self.selected = None;
            return None;
        }
        let next = match self.selected {
            None => self.len - 1,
            Some(0) => self.len - 1,
            Some(i) => i - 1,
        };
        self.selected = Some(next);
        self.selected
    }

    /// Clear the selection without changing the list length —
    /// the reset a filter change applies (the palette rebuilds
    /// its lists on every keystroke, so a stale index would
    /// point at a different row).
    pub fn reset(&mut self) {
        self.selected = None;
    }

    /// Set a new list length (the list was rebuilt). A selection
    /// that still fits is kept; one past the new end clamps to
    /// the last row; an empty list clears the selection.
    pub fn set_len(&mut self, len: usize) {
        self.len = len;
        if let Some(sel) = self.selected {
            if sel >= len {
                self.selected = len.checked_sub(1);
            }
        }
    }

    /// Select a specific row, if it exists.
    pub fn select(&mut self, idx: usize) {
        if idx < self.len {
            self.selected = Some(idx);
        }
    }
}

/// The kinds of control the settings overlay's stop list is
/// built from, in the order they appear in the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    Switch,
    DropDown,
    Button,
    Entry,
}

/// What Confirm does on a settings stop of each kind. Moving
/// the highlight never changes a value; only Confirm acts, and
/// it acts the way a click on that control would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopConfirm {
    /// Flip the switch (its active-notify handler saves config,
    /// exactly as a click does).
    FlipSwitch,
    /// Cycle the dropdown to its next value. A programmatic
    /// popover open does not present on the handheld's GTK/niri
    /// stack (proven Dec 30, 2026: the popover reports visible
    /// but never maps), so the gamepad path never opens it —
    /// Confirm advances the selection instead, which persists
    /// through the same selected-item-notify a popover pick
    /// would fire. Left/Right on the stop cycle backward and
    /// forward. Mouse users still get the real popover; this
    /// path is gamepad-only.
    CycleDropDown,
    /// Activate the button (Save, Remove, Add Binding).
    ActivateButton,
    /// Enter the text sub-state: the entry takes real focus so
    /// typing (OSK on the handheld) works normally, until
    /// Confirm or Back exits back to row navigation.
    EnterText,
}

pub fn stop_confirm(kind: StopKind) -> StopConfirm {
    match kind {
        StopKind::Switch => StopConfirm::FlipSwitch,
        StopKind::DropDown => StopConfirm::CycleDropDown,
        StopKind::Button => StopConfirm::ActivateButton,
        StopKind::Entry => StopConfirm::EnterText,
    }
}

/// The index a dropdown cycle lands on: one step from
/// `current` in the given direction, wrapping at both ends.
/// An empty model has nowhere to go (None). An out-of-range
/// `current` — GTK reports u32::MAX when nothing is selected —
/// lands on an end: the first item going forward, the last
/// going backward.
pub fn cycled_index(current: u32, len: u32, forward: bool) -> Option<u32> {
    if len == 0 {
        return None;
    }
    if current >= len {
        return Some(if forward { 0 } else { len - 1 });
    }
    if forward {
        Some((current + 1) % len)
    } else {
        Some((current + len - 1) % len)
    }
}

/// What an Escape means while the settings overlay is open, once
/// the popover case has been ruled out by the caller (a focused
/// widget inside a Popover means GTK owns the key and closes the
/// popover itself): inside the text sub-state, Escape leaves the
/// sub-state; anywhere else, it closes the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEsc {
    ExitText,
    Close,
}

pub fn settings_esc(in_text: bool) -> SettingsEsc {
    if in_text {
        SettingsEsc::ExitText
    } else {
        SettingsEsc::Close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- command_kind ---

    #[test]
    fn kind_classifies_url_commands_via_the_shared_table() {
        for name in ["open", "new-window-open", "open-external"] {
            assert_eq!(command_kind(name), CommandKind::Url, "{name}");
        }
    }

    #[test]
    fn kind_classifies_text_arg_commands() {
        for name in [
            "search",
            "search-add",
            "search-del",
            "find",
            "delete-history",
            "bookmark-del",
            "compat-add",
            "compat-del",
            "chromium-add",
            "chromium-del",
            "open-chromium",
        ] {
            assert_eq!(command_kind(name), CommandKind::TextArg, "{name}");
        }
    }

    #[test]
    fn kind_classifies_optional_arg_commands() {
        // bookmark-add's bare form bookmarks the current page —
        // a complete action — so it is not a text-arg command
        // for Confirm purposes. bookmark-del has no bare form
        // and must not classify here.
        assert_eq!(command_kind("bookmark-add"), CommandKind::OptionalArg);
        assert_eq!(command_kind("bookmark-del"), CommandKind::TextArg);
    }

    #[test]
    fn kind_classifies_no_arg_commands() {
        for name in [
            "back",
            "forward",
            "reload",
            "settings",
            "downloads",
            "duplicate",
            "copy-address",
            "default-browser",
            "cac-status",
            "clear-site-data",
            "clear-cookies",
            "reload-theme",
            "compat-list",
            "chromium-list",
            "bookmarks",
            "wifi-login",
            "install-app",
            "login",
            "totp",
        ] {
            assert_eq!(command_kind(name), CommandKind::NoArg, "{name}");
        }
    }

    // --- confirm_outcome ---

    #[test]
    fn confirm_without_navigation_is_none_in_both_columns() {
        for kind in [CommandKind::Url, CommandKind::TextArg, CommandKind::NoArg] {
            assert_eq!(confirm_outcome(Column::Command, kind, false), ConfirmOutcome::None);
            assert_eq!(confirm_outcome(Column::History, kind, false), ConfirmOutcome::None);
        }
    }

    #[test]
    fn confirm_on_url_command_populates_to_advance_columns() {
        assert_eq!(
            confirm_outcome(Column::Command, CommandKind::Url, true),
            ConfirmOutcome::Populate
        );
    }

    #[test]
    fn confirm_on_text_arg_command_populates_for_typing() {
        assert_eq!(
            confirm_outcome(Column::Command, CommandKind::TextArg, true),
            ConfirmOutcome::Populate
        );
    }

    #[test]
    fn confirm_on_no_arg_command_executes() {
        assert_eq!(
            confirm_outcome(Column::Command, CommandKind::NoArg, true),
            ConfirmOutcome::Execute
        );
    }

    #[test]
    fn confirm_on_optional_arg_command_executes_the_bare_form() {
        // One RT press on bookmark-add bookmarks the current
        // page — no populate step, no second confirm.
        assert_eq!(
            confirm_outcome(Column::Command, CommandKind::OptionalArg, true),
            ConfirmOutcome::Execute
        );
    }

    // --- lateral_target ---

    #[test]
    fn lateral_moves_between_columns_only_with_an_empty_entry() {
        assert_eq!(
            lateral_target(Column::Command, true, true),
            Some(Column::History)
        );
        assert_eq!(
            lateral_target(Column::History, true, false),
            Some(Column::Command)
        );
        // Already at the edge: no wrap.
        assert_eq!(lateral_target(Column::Command, true, false), None);
        assert_eq!(lateral_target(Column::History, true, true), None);
        // Text present: the keys belong to the entry's cursor.
        assert_eq!(lateral_target(Column::Command, false, true), None);
        assert_eq!(lateral_target(Column::History, false, false), None);
    }

    #[test]
    fn confirm_on_history_item_populates_and_executes_in_one_press() {
        // Gabriel's flow: command → RT → item → RT → done. The
        // kind is irrelevant in the History column.
        for kind in [CommandKind::Url, CommandKind::TextArg, CommandKind::NoArg] {
            assert_eq!(
                confirm_outcome(Column::History, kind, true),
                ConfirmOutcome::PopulateAndExecute,
                "{kind:?}"
            );
        }
    }

    // --- back_step ---

    fn ctx(column: Column, navigated: bool, has_filter: bool, in_argument: bool) -> BackContext {
        BackContext { column, navigated, has_filter, in_argument }
    }

    #[test]
    fn back_from_history_returns_to_command_column() {
        // Whether or not a history selection is engaged, and
        // whether the press is Escape or B.
        for is_escape in [true, false] {
            for navigated in [true, false] {
                let step = back_step(&ctx(Column::History, navigated, true, true), is_escape);
                if !is_escape && !navigated {
                    // The one exception: B in argument territory
                    // with no navigation engaged is text.
                    assert_eq!(step, BackStep::TypeText);
                } else {
                    assert_eq!(step, BackStep::ToCommandColumn, "esc={is_escape} nav={navigated}");
                }
            }
        }
    }

    #[test]
    fn back_ladder_in_command_column_runs_deselect_clear_close() {
        // Navigation engaged → deselect (filter text is also
        // present here; deselect still wins — it is the more
        // specific state).
        assert_eq!(
            back_step(&ctx(Column::Command, true, true, false), true),
            BackStep::Deselect
        );
        // No navigation, filter text present → clear it.
        assert_eq!(
            back_step(&ctx(Column::Command, false, true, false), true),
            BackStep::ClearFilter
        );
        // Nothing engaged, nothing typed → close.
        assert_eq!(
            back_step(&ctx(Column::Command, false, false, false), true),
            BackStep::Close
        );
        // The same ladder for the B key (slash) outside argument
        // territory.
        assert_eq!(
            back_step(&ctx(Column::Command, true, false, false), false),
            BackStep::Deselect
        );
        assert_eq!(
            back_step(&ctx(Column::Command, false, true, false), false),
            BackStep::ClearFilter
        );
        assert_eq!(
            back_step(&ctx(Column::Command, false, false, false), false),
            BackStep::Close
        );
    }

    #[test]
    fn slash_in_argument_territory_without_navigation_is_text() {
        // Typing a URL for `open` (History column, no selection
        // engaged): slashes are part of the URL.
        assert_eq!(
            back_step(&ctx(Column::History, false, true, true), false),
            BackStep::TypeText
        );
        // Typing a query for a text-arg command (Command column,
        // argument territory): same ruling.
        assert_eq!(
            back_step(&ctx(Column::Command, false, true, true), false),
            BackStep::TypeText
        );
        // But Escape in the same states still climbs the ladder —
        // Escape is never text.
        assert_eq!(
            back_step(&ctx(Column::History, false, true, true), true),
            BackStep::ToCommandColumn
        );
        assert_eq!(
            back_step(&ctx(Column::Command, false, true, true), true),
            BackStep::ClearFilter
        );
        // And with navigation engaged, B steps back even from
        // argument territory — the pad user is navigating, not
        // typing.
        assert_eq!(
            back_step(&ctx(Column::Command, true, true, true), false),
            BackStep::Deselect
        );
    }

    // --- route_ctrl_i ---

    #[test]
    fn ctrl_i_with_gamepad_off_is_always_default() {
        for hints in [false, true] {
            for overlay in [false, true] {
                assert_eq!(
                    route_ctrl_i(false, hints, overlay),
                    CtrlIRoute::Default,
                    "hints={hints} overlay={overlay}"
                );
            }
        }
    }

    #[test]
    fn ctrl_i_hints_claim_the_key_ahead_of_overlays() {
        assert_eq!(route_ctrl_i(true, true, true), CtrlIRoute::HintToken);
        assert_eq!(route_ctrl_i(true, true, false), CtrlIRoute::HintToken);
    }

    #[test]
    fn ctrl_i_overlay_open_is_confirm() {
        assert_eq!(route_ctrl_i(true, false, true), CtrlIRoute::OverlayConfirm);
    }

    #[test]
    fn ctrl_i_plain_page_is_default_insert_meaning() {
        assert_eq!(route_ctrl_i(true, false, false), CtrlIRoute::Default);
    }

    // --- ColumnNav ---

    #[test]
    fn column_nav_first_down_selects_first_row_and_wraps() {
        let mut nav = ColumnNav::new(3);
        assert_eq!(nav.selected(), None);
        assert_eq!(nav.move_down(), Some(0));
        assert_eq!(nav.move_down(), Some(1));
        assert_eq!(nav.move_down(), Some(2));
        // Wraparound at the end.
        assert_eq!(nav.move_down(), Some(0));
    }

    #[test]
    fn column_nav_first_up_selects_last_row_and_wraps() {
        let mut nav = ColumnNav::new(3);
        assert_eq!(nav.move_up(), Some(2));
        assert_eq!(nav.move_up(), Some(1));
        assert_eq!(nav.move_up(), Some(0));
        // Wraparound at the start.
        assert_eq!(nav.move_up(), Some(2));
    }

    #[test]
    fn column_nav_empty_list_never_selects() {
        let mut nav = ColumnNav::new(0);
        assert_eq!(nav.move_down(), None);
        assert_eq!(nav.move_up(), None);
        assert_eq!(nav.selected(), None);
    }

    #[test]
    fn column_nav_reset_clears_selection_and_first_down_lands_on_zero() {
        let mut nav = ColumnNav::new(5);
        nav.move_down();
        nav.move_down();
        nav.move_down();
        assert_eq!(nav.selected(), Some(2));
        // Filter change: selection cleared; the next Down starts
        // from the top of the rebuilt list, not from a stale
        // index into different rows.
        nav.reset();
        assert_eq!(nav.selected(), None);
        assert_eq!(nav.move_down(), Some(0));
    }

    #[test]
    fn column_nav_set_len_clamps_selection() {
        let mut nav = ColumnNav::new(5);
        nav.select(4);
        nav.set_len(3);
        assert_eq!(nav.selected(), Some(2));
        nav.set_len(0);
        assert_eq!(nav.selected(), None);
        // A selection that still fits is kept.
        let mut nav = ColumnNav::new(5);
        nav.select(1);
        nav.set_len(4);
        assert_eq!(nav.selected(), Some(1));
        // Growing the list keeps the selection too.
        nav.set_len(9);
        assert_eq!(nav.selected(), Some(1));
    }

    #[test]
    fn column_nav_select_rejects_out_of_range() {
        let mut nav = ColumnNav::new(2);
        nav.select(2);
        assert_eq!(nav.selected(), None);
        nav.select(1);
        assert_eq!(nav.selected(), Some(1));
    }

    // --- Settings stops ---

    #[test]
    fn stop_confirm_maps_each_kind_to_its_click_equivalent() {
        assert_eq!(stop_confirm(StopKind::Switch), StopConfirm::FlipSwitch);
        assert_eq!(stop_confirm(StopKind::DropDown), StopConfirm::CycleDropDown);
        assert_eq!(stop_confirm(StopKind::Button), StopConfirm::ActivateButton);
        assert_eq!(stop_confirm(StopKind::Entry), StopConfirm::EnterText);
    }

    // --- cycled_index ---

    #[test]
    fn cycled_index_steps_and_wraps_forward() {
        assert_eq!(cycled_index(0, 3, true), Some(1));
        assert_eq!(cycled_index(1, 3, true), Some(2));
        assert_eq!(cycled_index(2, 3, true), Some(0));
    }

    #[test]
    fn cycled_index_steps_and_wraps_backward() {
        assert_eq!(cycled_index(2, 3, false), Some(1));
        assert_eq!(cycled_index(1, 3, false), Some(0));
        assert_eq!(cycled_index(0, 3, false), Some(2));
    }

    #[test]
    fn cycled_index_single_item_stays_put() {
        assert_eq!(cycled_index(0, 1, true), Some(0));
        assert_eq!(cycled_index(0, 1, false), Some(0));
    }

    #[test]
    fn cycled_index_empty_model_has_nowhere_to_go() {
        assert_eq!(cycled_index(0, 0, true), None);
        assert_eq!(cycled_index(0, 0, false), None);
    }

    #[test]
    fn cycled_index_invalid_current_lands_on_an_end() {
        // GTK's "nothing selected" sentinel.
        assert_eq!(cycled_index(u32::MAX, 3, true), Some(0));
        assert_eq!(cycled_index(u32::MAX, 3, false), Some(2));
        // Any other out-of-range value behaves the same.
        assert_eq!(cycled_index(7, 3, true), Some(0));
        assert_eq!(cycled_index(7, 3, false), Some(2));
    }

    #[test]
    fn settings_esc_exits_text_before_it_closes() {
        assert_eq!(settings_esc(true), SettingsEsc::ExitText);
        assert_eq!(settings_esc(false), SettingsEsc::Close);
    }
}
