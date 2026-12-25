//! Configurable global key bindings.
//!
//! Pure: a [`Keymap`] is an ordered list of [`Keybind`]s — (modifier mask,
//! keysym) → [`Action`]. The binary layers the configuration file over the
//! built-in defaults and matches each non-captured key press against it.
//! Keeping this module in `tessera-desktop` (no gfx, optics-ui, or Wayland dependency)
//! lets the binding table and name resolvers be unit-tested in isolation.
//!
//! Matching is exact on the depressed modifier mask: a binding fires only when
//! the active modifiers equal its mask exactly (so `Super+Q` does not also
//! fire on `Ctrl+Super+Q`). This is predictable and unambiguous; lock state
//! (CapsLock, NumLock) lives in xkbcommon's `locked` mask and does not pollute
//! the `depressed` mask the matcher reads.

use tessera_primitives::input::{
    Mods, XKB_KEY_BackSpace, XKB_KEY_Down, XKB_KEY_Escape, XKB_KEY_ISO_Left_Tab, XKB_KEY_Print,
    XKB_KEY_Return, XKB_KEY_Tab, XKB_KEY_Up,
};

/// A compositor action a key binding can trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Open or close the Pivot system intent and action surface.
    TogglePivot,
    /// Open or close the window/workspace vista (M9).
    ToggleVista,
    /// Open or close Dial, the quick-controls sheet (ADR-0080, ADR-0347).
    ToggleDial,
    /// Open or close Echo (notification history).
    ToggleEcho,
    /// Close the currently focused toplevel.
    CloseFocused,
    /// Move keyboard focus to the next mapped toplevel (forward).
    CycleFocus,
    /// Move keyboard focus to the previous mapped toplevel (backward).
    CycleFocusBack,
    /// Switch to the next workspace on the focused output (ADR-0025).
    WorkspaceNext,
    /// Switch to the previous workspace on the focused output.
    WorkspacePrev,
    /// Toggle the focused toplevel between fullscreen and its prior state.
    ///
    /// The compositor-side counterpart of the client's
    /// `xdg_toplevel.set_fullscreen`/`unset_fullscreen` requests: it puts a
    /// window that never asked for fullscreen — a windowed game, for
    /// example — into the same output-covering, chrome-suppressing state a
    /// native fullscreen request produces (one `XDG_TOPLEVEL_STATE_FULLSCREEN`
    /// configure, saved floating rect restored on exit).
    ToggleFullscreen,
    /// Toggle session-scoped Always-on-Top on the currently focused toplevel
    /// (ADR-0084, ADR-0256).
    ToggleAlwaysOnTop,
    /// Open or close the Skylight HUD's card (ADR-0312).
    ToggleSkylight,
    /// Open Aperture, the interactive screenshot region selector and pixel picker.
    Aperture,
    /// Create the Ink screen annotation canvas or toggle between Editing and
    /// Pinned passthrough modes (ADR-0316).
    ToggleInk,
    /// Clear all strokes and text from the Ink canvas without destroying it
    /// (ADR-0316).
    ClearInk,
    /// Destroy the Ink canvas and release all strokes and notes (ADR-0316).
    DestroyInk,
    /// Secure the current session with the trusted lock client.
    Lock,
    /// Quit the compositor.
    Quit,
}

impl Action {
    /// Whether this compositor action remains available while trusted shell
    /// chrome owns the keyboard.
    ///
    /// Modal chrome still receives ordinary navigation and text input, and
    /// actions that mutate obscured desktop state stay suppressed. The
    /// Pivot intent surface, Dial toggles, Aperture, and
    /// the emergency quit path are compositor-level controls that must
    /// remain reachable.
    const fn allowed_during_keyboard_capture(self) -> bool {
        matches!(
            self,
            Action::TogglePivot
                | Action::ToggleDial
                | Action::ToggleEcho
                | Action::ToggleSkylight
                | Action::Aperture
                | Action::ToggleInk
                | Action::ClearInk
                | Action::DestroyInk
                | Action::Lock
                | Action::Quit
        )
    }
}

/// One binding: an exact modifier mask plus a keysym, mapped to an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keybind {
    pub mods: Mods,
    pub keysym: u32,
    pub action: Action,
}

/// An ordered set of bindings; the first exact match wins.
#[derive(Debug, Clone, Default)]
pub struct Keymap {
    binds: Vec<Keybind>,
}

impl Keymap {
    /// Built-in defaults.
    pub fn defaults() -> Keymap {
        Keymap {
            binds: vec![
                kb(Mods::SUPER, XKB_KEY_Tab, Action::CycleFocus),
                kb(
                    Mods::SUPER | Mods::SHIFT,
                    XKB_KEY_Tab,
                    Action::CycleFocusBack,
                ),
                kb(Mods::SUPER, b' ' as u32, Action::TogglePivot),
                kb(Mods::SUPER, 0x6f, Action::ToggleVista), /* 'o' */
                kb(Mods::SUPER, 0x73, Action::ToggleDial),  /* 's' */
                kb(Mods::SUPER, b'n' as u32, Action::ToggleEcho),
                kb(Mods::SUPER, 0x71, Action::CloseFocused), /* 'q' */
                kb(Mods::SUPER, 0xff53, Action::WorkspaceNext), /* Right */
                kb(Mods::SUPER, 0xff51, Action::WorkspacePrev), /* Left */
                kb(Mods::SUPER, 0xffc8, Action::ToggleFullscreen), /* F11 */
                kb(
                    Mods::SUPER | Mods::SHIFT,
                    b't' as u32,
                    Action::ToggleAlwaysOnTop,
                ),
                kb(Mods::SUPER, b'l' as u32, Action::Lock),
                kb(Mods::NONE, XKB_KEY_Print, Action::Aperture), /* Print Screen */
                kb(Mods::SUPER | Mods::SHIFT, b'a' as u32, Action::ToggleInk),
                kb(
                    Mods::SUPER | Mods::SHIFT,
                    XKB_KEY_BackSpace,
                    Action::ClearInk,
                ),
                kb(
                    Mods::SUPER | Mods::CTRL | Mods::SHIFT,
                    b'a' as u32,
                    Action::DestroyInk,
                ),
                kb(Mods::SUPER | Mods::CTRL, b'q' as u32, Action::Quit),
                kb(Mods::SUPER | Mods::SHIFT, XKB_KEY_Return, Action::Quit),
            ],
        }
    }

    /// Prepend `overrides` so user bindings take precedence over the
    /// defaults. The returned keymap keeps the defaults as a fallback.
    pub fn with_overrides(mut self, overrides: Vec<Keybind>) -> Keymap {
        let mut combined = overrides;
        combined.append(&mut self.binds);
        Keymap { binds: combined }
    }

    /// Keep only bindings whose actions are available in the consuming
    /// product build. This leaves the model's portable action vocabulary and
    /// defaults feature-independent while allowing a composition root to
    /// avoid claiming input for components it did not compile.
    pub fn retain_actions(mut self, mut keep: impl FnMut(Action) -> bool) -> Keymap {
        self.binds.retain(|binding| keep(binding.action));
        self
    }

    /// Find the action for a pressed key. Modifier masks match exactly; ASCII
    /// letter keysyms are normalized to lowercase. First match wins.
    pub fn match_key(&self, mods: Mods, keysym: u32) -> Option<Action> {
        self.binds
            .iter()
            .find(|b| b.mods == mods && normalize_keysym(b.keysym) == normalize_keysym(keysym))
            .map(|b| b.action)
    }

    /// Match only compositor controls that remain available while trusted
    /// shell chrome owns the keyboard.
    pub fn match_key_during_keyboard_capture(&self, mods: Mods, keysym: u32) -> Option<Action> {
        self.match_key(mods, keysym)
            .filter(|action| action.allowed_during_keyboard_capture())
    }

    /// Number of bindings (for diagnostics / tests).
    pub fn len(&self) -> usize {
        self.binds.len()
    }

    /// Whether the keymap is empty.
    pub fn is_empty(&self) -> bool {
        self.binds.is_empty()
    }
}

const fn kb(mods: Mods, keysym: u32, action: Action) -> Keybind {
    Keybind {
        mods,
        keysym,
        action,
    }
}

const fn normalize_keysym(keysym: u32) -> u32 {
    if keysym >= b'A' as u32 && keysym <= b'Z' as u32 {
        keysym + (b'a' - b'A') as u32
    } else if keysym == XKB_KEY_ISO_Left_Tab {
        XKB_KEY_Tab
    } else {
        keysym
    }
}

pub fn mod_from_name(s: &str) -> Option<Mods> {
    Some(match s {
        "shift" => Mods::SHIFT,
        "ctrl" | "control" => Mods::CTRL,
        "alt" | "mod1" => Mods::ALT,
        "super" | "meta" | "logo" | "mod4" | "win" => Mods::SUPER,
        _ => return None,
    })
}

pub fn action_from_name(s: &str) -> Option<Action> {
    Some(match s.to_ascii_lowercase().as_str() {
        "pivot" | "togglepivot" | "prism" | "toggleprism" | "spotlight" | "launcher"
        | "togglelauncher" | "apps" => Action::TogglePivot,
        "vista" | "togglevista" => Action::ToggleVista,
        "dial" | "toggledial" | "toggle_dial" | "control_center" | "controlcenter" => {
            Action::ToggleDial
        }
        "echo" | "toggleecho" | "toggle_echo" | "notifications" => Action::ToggleEcho,
        "close" | "closefocused" => Action::CloseFocused,
        "cycle" | "next" => Action::CycleFocus,
        "prev" | "previous" | "cycleback" => Action::CycleFocusBack,
        "workspace_next" | "next_workspace" | "ws_next" => Action::WorkspaceNext,
        "workspace_prev" | "prev_workspace" | "ws_prev" => Action::WorkspacePrev,
        "fullscreen" | "toggle_fullscreen" | "togglefullscreen" => Action::ToggleFullscreen,
        "always_on_top" | "alwaysontop" | "toggle_always_on_top" | "pin_window" => {
            Action::ToggleAlwaysOnTop
        }
        "skylight" | "toggleskylight" | "show_skylight" => Action::ToggleSkylight,
        "aperture" | "screenshot" | "snapshot" | "prtsc" => Action::Aperture,
        "ink" | "toggle_ink" | "toggleink" | "annotation" | "annotate" | "toggle_annotation" => {
            Action::ToggleInk
        }
        "clear_ink" | "ink_clear" | "clear_annotation" | "annotation_clear" => Action::ClearInk,
        "destroy_ink" | "ink_destroy" | "close_ink" | "destroy_annotation"
        | "annotation_destroy" | "close_annotation" => Action::DestroyInk,
        "lock" | "lockscreen" | "lock_screen" => Action::Lock,
        "quit" | "exit" => Action::Quit,
        _ => return None,
    })
}

/// Resolve a key name to its XKB keysym. Letters are lowercase (modifiers like
/// Super do not shift them, so xkbcommon reports the lowercase keysym). Names
/// cover the common control keys; unknown names return `None`.
pub fn keysym_from_name(s: &str) -> Option<u32> {
    let lower = s.to_ascii_lowercase();
    let mut chars = lower.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => {
            return Some(c.to_ascii_lowercase() as u32);
        }
        _ => {}
    }
    Some(match lower.as_str() {
        "space" => 0x20,
        "return" | "enter" => XKB_KEY_Return,
        "escape" | "esc" => XKB_KEY_Escape,
        "tab" => XKB_KEY_Tab,
        "backspace" | "bs" => XKB_KEY_BackSpace,
        "up" => XKB_KEY_Up,
        "down" => XKB_KEY_Down,
        "left" => 0xff51,
        "right" => 0xff53,
        "home" => 0xff50,
        "end" => 0xff57,
        "pageup" | "pgup" => 0xff55,
        "pagedown" | "pgdn" => 0xff56,
        "delete" | "del" => 0xffff,
        "print" | "prtsc" | "snapshot" => XKB_KEY_Print,
        "f1" => 0xffbe,
        "f2" => 0xffbf,
        "f3" => 0xffc0,
        "f4" => 0xffc1,
        "f5" => 0xffc2,
        "f6" => 0xffc3,
        "f7" => 0xffc4,
        "f8" => 0xffc5,
        "f9" => 0xffc6,
        "f10" => 0xffc7,
        "f11" => 0xffc8,
        "f12" => 0xffc9,
        _ => return None,
    })
}

/// Maximum interval (milliseconds) between two bare `Super` taps to trigger
/// the transient Skylight HUD (`[INV-SKYLIGHT-03]`, ADR-0255).
pub const DOUBLE_SUPER_WINDOW_MS: u64 = 300;

/// Pure state machine recognizing two consecutive bare `Super` press/release
/// pairs within [`DOUBLE_SUPER_WINDOW_MS`] with no intervening chord key or
/// pointer button (`[INV-SKYLIGHT-03]`).
#[derive(Debug, Default, Clone)]
pub struct DoubleSuperDetector {
    super_down: bool,
    chord_dirtied: bool,
    last_bare_release_ms: Option<u64>,
}

impl DoubleSuperDetector {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            super_down: false,
            chord_dirtied: false,
            last_bare_release_ms: None,
        }
    }

    /// Record a bare `Super` modifier key press.
    pub fn on_super_press(&mut self, other_mods_held: bool) {
        self.super_down = true;
        self.chord_dirtied = other_mods_held;
    }

    /// Record any non-Super key press or pointer button event, cancelling any
    /// in-progress bare tap so `Super+<key>` / `Super+drag` never triggers.
    pub fn on_other_input(&mut self) {
        if self.super_down {
            self.chord_dirtied = true;
        }
        self.last_bare_release_ms = None;
    }

    /// Record a `Super` key release at monotonic timestamp `now_ms`. Returns
    /// `true` when this completes a clean double-tap within the window.
    pub fn on_super_release(&mut self, now_ms: u64) -> bool {
        let was_clean = self.super_down && !self.chord_dirtied;
        self.super_down = false;
        self.chord_dirtied = false;
        if !was_clean {
            self.last_bare_release_ms = None;
            return false;
        }
        if let Some(prev_ms) = self.last_bare_release_ms
            && now_ms.saturating_sub(prev_ms) <= DOUBLE_SUPER_WINDOW_MS
        {
            self.last_bare_release_ms = None;
            return true;
        }
        self.last_bare_release_ms = Some(now_ms);
        false
    }

    /// Reset all pending tap state (e.g., on session lock or focus loss).
    pub fn reset(&mut self) {
        self.super_down = false;
        self.chord_dirtied = false;
        self.last_bare_release_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_primitives::input::XKB_KEY_NoSymbol;

    #[test]
    fn defaults_match_documented_bindings() {
        let km = Keymap::defaults();
        // Super+Tab → CycleFocus forward.
        assert_eq!(
            km.match_key(Mods::SUPER, XKB_KEY_Tab),
            Some(Action::CycleFocus)
        );
        // Super+Shift+Tab → backward.
        assert_eq!(
            km.match_key(Mods::SUPER | Mods::SHIFT, XKB_KEY_Tab),
            Some(Action::CycleFocusBack)
        );
        assert_eq!(
            km.match_key(Mods::SUPER | Mods::SHIFT, XKB_KEY_ISO_Left_Tab),
            Some(Action::CycleFocusBack)
        );
        // Super+Space → Pivot.
        assert_eq!(
            km.match_key(Mods::SUPER, b' ' as u32),
            Some(Action::TogglePivot)
        );
        assert_eq!(km.match_key(Mods::SUPER, b'a' as u32), None);
        // Super+S → Dial.
        assert_eq!(
            km.match_key(Mods::SUPER, b's' as u32),
            Some(Action::ToggleDial)
        );
        // The old Super+Return default is gone.
        assert_eq!(km.match_key(Mods::SUPER, XKB_KEY_Return), None);
        // Super+Ctrl+Q → quit.
        assert_eq!(
            km.match_key(Mods::SUPER | Mods::CTRL, b'q' as u32),
            Some(Action::Quit)
        );
        // Super+Shift+Return remains an alternate quit binding.
        assert_eq!(
            km.match_key(Mods::SUPER | Mods::SHIFT, XKB_KEY_Return),
            Some(Action::Quit)
        );
        // Super+q → close focused ('q' keysym 0x71).
        assert_eq!(km.match_key(Mods::SUPER, 0x71), Some(Action::CloseFocused));
        // Bare Print → screenshot.
        assert_eq!(
            km.match_key(Mods::NONE, XKB_KEY_Print),
            Some(Action::Aperture)
        );
        // Super+L → secure session lock.
        assert_eq!(km.match_key(Mods::SUPER, b'l' as u32), Some(Action::Lock));
        // Super+F11 → toggle fullscreen (0xffc8).
        assert_eq!(
            km.match_key(Mods::SUPER, 0xffc8),
            Some(Action::ToggleFullscreen)
        );
        // Bare F11 is left to the focused client (in-app fullscreen).
        assert_eq!(km.match_key(Mods::NONE, 0xffc8), None);
        // Bare modifier keys never match (no keysym).
        assert_eq!(km.match_key(Mods::SUPER, XKB_KEY_NoSymbol), None);
    }

    #[test]
    fn exact_modifier_match_excludes_extra_mods() {
        let km = Keymap::defaults();
        // Super+Tab must NOT fire when Ctrl is also held.
        assert_eq!(km.match_key(Mods::SUPER | Mods::CTRL, XKB_KEY_Tab), None);
    }

    #[test]
    fn only_modal_safe_actions_bypass_keyboard_capture() {
        let km = Keymap::defaults();
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::NONE, XKB_KEY_Print),
            Some(Action::Aperture)
        );
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::SUPER, b' ' as u32),
            Some(Action::TogglePivot)
        );
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::SUPER, b's' as u32),
            Some(Action::ToggleDial)
        );
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::SUPER | Mods::CTRL, b'Q' as u32),
            Some(Action::Quit)
        );
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::SUPER, b'l' as u32),
            Some(Action::Lock)
        );
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::SUPER, 0x71),
            None
        );
        assert_eq!(
            km.match_key_during_keyboard_capture(Mods::SUPER, XKB_KEY_Tab),
            None
        );
    }

    #[test]
    fn override_takes_precedence_and_keeps_defaults() {
        let km =
            Keymap::defaults().with_overrides(vec![kb(Mods::SUPER, 0x20, Action::TogglePivot)]);
        // Override present.
        assert_eq!(km.match_key(Mods::SUPER, 0x20), Some(Action::TogglePivot));
        // Defaults still present.
        assert_eq!(
            km.match_key(Mods::SUPER, XKB_KEY_Tab),
            Some(Action::CycleFocus)
        );
        assert!(km.len() >= 6);
    }

    #[test]
    fn action_filter_removes_unavailable_bindings() {
        let km = Keymap::defaults().retain_actions(|action| action != Action::TogglePivot);
        assert_eq!(km.match_key(Mods::SUPER, b' ' as u32), None);
        assert_eq!(km.match_key(Mods::SUPER, 0x6f), Some(Action::ToggleVista));
    }

    #[test]
    fn keysym_name_round_trips_letters_and_controls() {
        assert_eq!(keysym_from_name("q"), Some(0x71));
        assert_eq!(keysym_from_name("Q"), Some(0x71));
        assert_eq!(keysym_from_name("1"), Some(0x31));
        assert_eq!(keysym_from_name("space"), Some(0x20));
        assert_eq!(keysym_from_name("return"), Some(XKB_KEY_Return));
        assert_eq!(keysym_from_name("print"), Some(XKB_KEY_Print));
        assert_eq!(keysym_from_name("prtsc"), Some(XKB_KEY_Print));
        assert_eq!(keysym_from_name("f4"), Some(0xffc1));
        assert_eq!(keysym_from_name("nonsense"), None);
    }

    #[test]
    fn pivot_action_accepts_documented_names() {
        assert_eq!(action_from_name("pivot"), Some(Action::TogglePivot));
        assert_eq!(action_from_name("togglepivot"), Some(Action::TogglePivot));
    }

    /// Every alias the reference documents resolves, so a user who writes the
    /// name they read in the manual gets the action they expect.
    #[test]
    fn documented_pivot_aliases_resolve() {
        for name in [
            "pivot",
            "togglepivot",
            "prism",
            "toggleprism",
            "spotlight",
            "launcher",
            "togglelauncher",
            "apps",
        ] {
            assert_eq!(
                action_from_name(name),
                Some(Action::TogglePivot),
                "documented alias `{name}` must resolve"
            );
        }
    }

    #[test]
    fn fullscreen_action_accepts_documented_names() {
        assert_eq!(
            action_from_name("fullscreen"),
            Some(Action::ToggleFullscreen)
        );
        assert_eq!(
            action_from_name("toggle_fullscreen"),
            Some(Action::ToggleFullscreen)
        );
        assert_eq!(
            action_from_name("togglefullscreen"),
            Some(Action::ToggleFullscreen)
        );
        assert_eq!(action_from_name("maximize"), None);
    }

    #[test]
    fn echo_ink_aperture_actions_accept_canonical_and_legacy_names() {
        assert_eq!(action_from_name("echo"), Some(Action::ToggleEcho));
        assert_eq!(action_from_name("toggleecho"), Some(Action::ToggleEcho));
        assert_eq!(action_from_name("toggle_echo"), Some(Action::ToggleEcho));
        assert_eq!(action_from_name("notifications"), Some(Action::ToggleEcho));
        assert_eq!(
            Keymap::defaults().match_key_during_keyboard_capture(Mods::SUPER, b'n' as u32),
            Some(Action::ToggleEcho)
        );

        assert_eq!(action_from_name("aperture"), Some(Action::Aperture));
        assert_eq!(action_from_name("screenshot"), Some(Action::Aperture));
        assert_eq!(action_from_name("snapshot"), Some(Action::Aperture));
        assert_eq!(action_from_name("prtsc"), Some(Action::Aperture));

        assert_eq!(action_from_name("ink"), Some(Action::ToggleInk));
        assert_eq!(action_from_name("toggle_ink"), Some(Action::ToggleInk));
        assert_eq!(action_from_name("annotation"), Some(Action::ToggleInk));
        assert_eq!(action_from_name("clear_ink"), Some(Action::ClearInk));
        assert_eq!(action_from_name("clear_annotation"), Some(Action::ClearInk));
        assert_eq!(action_from_name("destroy_ink"), Some(Action::DestroyInk));
        assert_eq!(
            action_from_name("destroy_annotation"),
            Some(Action::DestroyInk)
        );
    }

    #[test]
    fn dial_action_accepts_canonical_and_legacy_names() {
        assert_eq!(action_from_name("dial"), Some(Action::ToggleDial));
        assert_eq!(action_from_name("toggle_dial"), Some(Action::ToggleDial));
        assert_eq!(action_from_name("control_center"), Some(Action::ToggleDial));
        assert_eq!(action_from_name("controlcenter"), Some(Action::ToggleDial));
    }

    #[test]
    fn mod_aliases_resolve() {
        assert_eq!(mod_from_name("super"), Some(Mods::SUPER));
        assert_eq!(mod_from_name("win"), Some(Mods::SUPER));
        assert_eq!(mod_from_name("control"), Some(Mods::CTRL));
        assert_eq!(mod_from_name("mod1"), Some(Mods::ALT));
        assert_eq!(mod_from_name("shift"), Some(Mods::SHIFT));
        assert_eq!(mod_from_name("caps"), None);
    }

    #[test]
    fn double_super_fires_only_on_two_clean_bare_taps_within_window() {
        let mut d = DoubleSuperDetector::new();
        // First bare tap
        d.on_super_press(false);
        assert!(!d.on_super_release(100));
        // Second bare tap within 300ms window -> fires
        d.on_super_press(false);
        assert!(d.on_super_release(280));
        // Third tap does not re-fire immediately
        d.on_super_press(false);
        assert!(!d.on_super_release(320));
        // Intervening key cancels pending sequence
        d.on_other_input();
        d.on_super_press(false);
        assert!(!d.on_super_release(400));
        // Chord (Super + key) never counts as a bare tap
        d.on_super_press(false);
        d.on_other_input();
        assert!(!d.on_super_release(500));
        // Outside window (> 300ms) does not fire
        d.on_super_press(false);
        assert!(!d.on_super_release(1000));
        d.on_super_press(false);
        assert!(!d.on_super_release(1400));
    }
}
