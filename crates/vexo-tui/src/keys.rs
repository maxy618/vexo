use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    OpenSettings,
    CycleEffort,
    CycleMode,
    ToggleInspector,
    SmartCtrlC,
}

#[derive(Debug, Clone, Copy)]
pub struct KeyBinding {
    pub action: Action,
    pub key: char,
    pub modifiers: KeyModifiers,
    pub label: &'static str,
    pub description: &'static str,
}

/// Reserved terminal control keys that must never be hijacked by custom shortcuts.
pub fn is_reserved_terminal_ctrl(ch: char) -> bool {
    matches!(
        ch.to_ascii_lowercase(),
        'i' | 'm' | 'j' | 'h' | 's' | 'q' | 'z' | 'd'
    )
}

/// Central conflict-checked hotkey table for vexo.
pub const BINDINGS: &[KeyBinding] = &[
    KeyBinding {
        action: Action::OpenSettings,
        key: 'p',
        modifiers: KeyModifiers::CONTROL,
        label: "ctrl+p",
        description: "settings",
    },
    KeyBinding {
        action: Action::CycleEffort,
        key: 'e',
        modifiers: KeyModifiers::CONTROL,
        label: "ctrl+e",
        description: "effort",
    },
    KeyBinding {
        action: Action::CycleMode,
        key: 't',
        modifiers: KeyModifiers::CONTROL,
        label: "ctrl+t",
        description: "mode",
    },
    KeyBinding {
        action: Action::ToggleInspector,
        key: 'o',
        modifiers: KeyModifiers::CONTROL,
        label: "ctrl+o",
        description: "trace",
    },
    KeyBinding {
        action: Action::SmartCtrlC,
        key: 'c',
        modifiers: KeyModifiers::CONTROL,
        label: "ctrl+c",
        description: "smart close/clear/cancel",
    },
];

pub fn matches_action(event: &KeyEvent, action: Action) -> bool {
    let Some(binding) = BINDINGS.iter().find(|b| b.action == action) else {
        return false;
    };
    matches!(
        event.code,
        KeyCode::Char(c) if c.to_ascii_lowercase() == binding.key
    ) && event.modifiers.contains(binding.modifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keybinding_table_is_conflict_free_and_respects_reserved_terminal_keys() {
        let mut seen = std::collections::HashSet::new();
        for b in BINDINGS {
            assert!(
                seen.insert((b.key, b.modifiers)),
                "duplicate binding for {:?}",
                b
            );
            assert!(
                !is_reserved_terminal_ctrl(b.key),
                "reserved terminal control key '{}' must not be bound",
                b.key
            );
        }
        for reserved in ['i', 'm', 'j', 'h', 's', 'q', 'z', 'd'] {
            assert!(is_reserved_terminal_ctrl(reserved));
            assert!(
                !BINDINGS
                    .iter()
                    .any(|b| b.modifiers.contains(KeyModifiers::CONTROL) && b.key == reserved),
                "reserved Ctrl+{reserved} is bound in BINDINGS"
            );
        }
    }
}
