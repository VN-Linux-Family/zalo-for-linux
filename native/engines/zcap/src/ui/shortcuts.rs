//! User-facing `ZaloCap` shortcuts (Windows key map).

use gpui::Modifiers;

use crate::annotate::Tool;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum KeyAction {
    Escape,
    Accept,
    Copy,
    Save,
    Undo,
    Redo,
    Delete,
    Tool(Tool),
    ZoomIn,
    ZoomOut,
    Nudge(f32, f32),
}

pub(super) fn resolve(key: &str, modifiers: Modifiers, accept: bool) -> Option<KeyAction> {
    let key = key.to_ascii_lowercase();
    let control = modifiers.control || modifiers.platform;
    if control {
        return match key.as_str() {
            "z" if modifiers.shift => Some(KeyAction::Redo),
            "z" => Some(KeyAction::Undo),
            "y" => Some(KeyAction::Redo),
            "c" => Some(KeyAction::Copy),
            "s" => Some(KeyAction::Save),
            "+" | "=" => Some(KeyAction::ZoomIn),
            "-" => Some(KeyAction::ZoomOut),
            _ => None,
        };
    }
    if modifiers.alt {
        return match key.as_str() {
            "a" => Some(KeyAction::Tool(Tool::Arrow)),
            "b" => Some(KeyAction::Tool(Tool::Mosaic)),
            "c" => Some(KeyAction::Tool(Tool::Ellipse)),
            "d" => Some(KeyAction::Tool(Tool::Doodle)),
            "r" => Some(KeyAction::Tool(Tool::Rect)),
            "t" => Some(KeyAction::Tool(Tool::Text)),
            _ => None,
        };
    }
    match key.as_str() {
        "escape" => Some(KeyAction::Escape),
        "enter" => accept.then_some(KeyAction::Accept),
        "backspace" | "delete" => Some(KeyAction::Delete),
        "arrowleft" => Some(KeyAction::Nudge(-1.0, 0.0)),
        "arrowright" => Some(KeyAction::Nudge(1.0, 0.0)),
        "arrowup" => Some(KeyAction::Nudge(0.0, -1.0)),
        "arrowdown" => Some(KeyAction::Nudge(0.0, 1.0)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Modifiers::default()
        }
    }

    fn with_ctrl_shift() -> Modifiers {
        Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        }
    }

    fn with_ctrl() -> Modifiers {
        Modifiers {
            control: true,
            ..Modifiers::default()
        }
    }

    #[test]
    fn alt_maps_every_tool() {
        let cases = [
            ("a", Tool::Arrow),
            ("b", Tool::Mosaic),
            ("c", Tool::Ellipse),
            ("d", Tool::Doodle),
            ("r", Tool::Rect),
            ("t", Tool::Text),
        ];
        for (key, tool) in cases {
            assert_eq!(resolve(key, with_alt(), true), Some(KeyAction::Tool(tool)));
        }
    }

    #[test]
    fn redo_accepts_both_windows_shortcuts() {
        assert_eq!(resolve("z", with_ctrl_shift(), true), Some(KeyAction::Redo));
        assert_eq!(resolve("y", with_ctrl(), true), Some(KeyAction::Redo));
    }

    #[test]
    fn enter_does_not_accept_when_done_is_hidden() {
        assert_eq!(resolve("enter", Modifiers::default(), false), None);
        assert_eq!(
            resolve("enter", Modifiers::default(), true),
            Some(KeyAction::Accept)
        );
    }

    #[test]
    fn zoom_and_nudge_match_the_specification() {
        assert_eq!(resolve("=", with_ctrl(), true), Some(KeyAction::ZoomIn));
        assert_eq!(resolve("-", with_ctrl(), true), Some(KeyAction::ZoomOut));
        assert_eq!(
            resolve("ArrowLeft", Modifiers::default(), true),
            Some(KeyAction::Nudge(-1.0, 0.0))
        );
    }
}
