use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use ironrdp::{
    input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations},
    pdu::input::fast_path::FastPathInputEvent,
};

/// Preserve held modifiers around the clipboard channel's delayed Ctrl+V.
#[derive(Default)]
pub struct ShortcutState(std::collections::BTreeMap<u16, FastPathInputEvent>);
impl ShortcutState {
    pub fn observe(&mut self, events: &[FastPathInputEvent]) {
        use ironrdp::pdu::input::fast_path::KeyboardFlags;
        for event in events {
            if let FastPathInputEvent::KeyboardEvent(flags, code) = event {
                if !matches!(code, 0x1d | 0x38 | 0x2a | 0x36 | 0x5b | 0x5c) {
                    continue;
                }
                let key = u16::from(*code)
                    | if flags.contains(KeyboardFlags::EXTENDED) {
                        0xe000
                    } else {
                        0
                    };
                if flags.contains(KeyboardFlags::RELEASE) {
                    self.0.remove(&key);
                } else {
                    self.0.insert(key, *event);
                }
            }
        }
    }
    pub fn paste(&self) -> Vec<FastPathInputEvent> {
        use ironrdp::pdu::input::fast_path::KeyboardFlags;
        let mut events: Vec<_> = self
            .0
            .values()
            .filter_map(|event| {
                if let FastPathInputEvent::KeyboardEvent(flags, code) = event {
                    Some(FastPathInputEvent::KeyboardEvent(
                        *flags | KeyboardFlags::RELEASE,
                        *code,
                    ))
                } else {
                    None
                }
            })
            .collect();
        events.extend(
            [
                (KeyboardFlags::empty(), 0x1d),
                (KeyboardFlags::empty(), 0x2f),
                (KeyboardFlags::RELEASE, 0x2f),
                (KeyboardFlags::RELEASE, 0x1d),
            ]
            .map(|(flags, code)| FastPathInputEvent::KeyboardEvent(flags, code)),
        );
        events.extend(self.0.values().copied());
        events
    }
}

#[derive(Default)]
pub struct Input {
    database: Database,
    pointer_inside: bool,
}

impl Input {
    pub fn release(&mut self) -> Vec<FastPathInputEvent> {
        self.database.release_all().to_vec()
    }

    pub fn translate(
        &mut self,
        events: &[Event],
        modifiers: Modifiers,
        rect: Rect,
        size: [u16; 2],
    ) -> Vec<FastPathInputEvent> {
        let mut operations = Vec::new();
        self.modifiers(modifiers, &mut operations);
        for event in events {
            match event {
                Event::PointerMoved(position) => {
                    self.pointer_inside = rect.contains(*position);
                    if self.pointer_inside || self.database.mouse_buttons_state().any() {
                        operations
                            .push(Operation::MouseMove(remote_position(*position, rect, size)));
                    }
                }
                Event::PointerGone => self.pointer_inside = false,
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let button = match button {
                        PointerButton::Primary => MouseButton::Left,
                        PointerButton::Secondary => MouseButton::Right,
                        PointerButton::Middle => MouseButton::Middle,
                        PointerButton::Extra1 => MouseButton::X1,
                        PointerButton::Extra2 => MouseButton::X2,
                    };
                    // Send releases even after a drag leaves the desktop.
                    if !pressed || rect.contains(*pos) {
                        self.pointer_inside = rect.contains(*pos);
                        operations.push(Operation::MouseMove(remote_position(*pos, rect, size)));
                        operations.push(if *pressed {
                            Operation::MouseButtonPressed(button)
                        } else {
                            Operation::MouseButtonReleased(button)
                        });
                    }
                }
                Event::MouseWheel { unit, delta, .. } if self.pointer_inside => {
                    let scale = match unit {
                        egui::MouseWheelUnit::Line => 120.0,
                        egui::MouseWheelUnit::Point => 3.0,
                        egui::MouseWheelUnit::Page => 360.0,
                    };
                    for (is_vertical, value) in [(true, delta.y), (false, -delta.x)] {
                        if value != 0.0 {
                            operations.push(Operation::WheelRotations(WheelRotations {
                                is_vertical,
                                rotation_units: (value * scale).round().clamp(-255.0, 255.0) as i16,
                            }));
                        }
                    }
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    // Printable text uses Unicode so local keyboard layouts work.
                    // Navigation and shortcuts use physical PC scan codes.
                    self.modifiers(*modifiers, &mut operations);
                    let altgr_text = modifiers.ctrl
                        && modifiers.alt
                        && events.iter().any(|event| matches!(event, Event::Text(_)));
                    if (!pressed
                        || !printable(*key)
                        || ((modifiers.ctrl || modifiers.alt || modifiers.mac_cmd) && !altgr_text))
                        && let Some(code) = scancode(physical_key.unwrap_or(*key))
                    {
                        operations.push(if *pressed {
                            Operation::KeyPressed(code)
                        } else {
                            Operation::KeyReleased(code)
                        });
                    }
                }
                Event::Text(text) | Event::Paste(text) => {
                    self.modifiers(Modifiers::NONE, &mut operations);
                    for character in text.chars() {
                        // Pasted newlines and tabs are useful in terminals and editors.
                        if character == '\n' || character == '\t' {
                            let code =
                                Scancode::from_u16(if character == '\n' { 0x1c } else { 0x0f });
                            operations.extend([
                                Operation::KeyPressed(code),
                                Operation::KeyReleased(code),
                            ]);
                        } else if !character.is_control() {
                            operations.extend([
                                Operation::UnicodeKeyPressed(character),
                                Operation::UnicodeKeyReleased(character),
                            ]);
                        }
                    }
                    self.modifiers(modifiers, &mut operations);
                }
                Event::Copy => operations.extend(chord(&[0x1d, 0x2e])),
                Event::Cut => operations.extend(chord(&[0x1d, 0x2d])),
                _ => {}
            }
        }
        self.database.apply(operations).to_vec()
    }

    pub fn ctrl_alt_delete(&mut self) -> Vec<FastPathInputEvent> {
        self.shortcut(&[0x1d, 0x38, 0xe053])
    }

    pub fn shortcut(&mut self, codes: &[u16]) -> Vec<FastPathInputEvent> {
        let mut events = self.release();
        events.extend(self.database.apply(chord(codes)));
        events
    }

    fn modifiers(&self, modifiers: Modifiers, operations: &mut Vec<Operation>) {
        for (pressed, code) in [
            (modifiers.ctrl || modifiers.mac_cmd, 0x1d),
            (modifiers.alt, 0x38),
            (modifiers.shift, 0x2a),
        ] {
            let code = Scancode::from_u16(code);
            // Database::apply repeats a keydown. Compare with the pending state
            // as well, since one frame can contain several modifier changes.
            let current = operations
                .iter()
                .rev()
                .find_map(|operation| match operation {
                    Operation::KeyPressed(key) if *key == code => Some(true),
                    Operation::KeyReleased(key) if *key == code => Some(false),
                    _ => None,
                })
                .unwrap_or_else(|| self.database.is_key_pressed(code));
            if pressed != current {
                operations.push(if pressed {
                    Operation::KeyPressed(code)
                } else {
                    Operation::KeyReleased(code)
                });
            }
        }
    }
}

fn chord(codes: &[u16]) -> Vec<Operation> {
    codes
        .iter()
        .map(|code| Operation::KeyPressed(Scancode::from_u16(*code)))
        .chain(
            codes
                .iter()
                .rev()
                .map(|code| Operation::KeyReleased(Scancode::from_u16(*code))),
        )
        .collect()
}

fn remote_position(position: Pos2, rect: Rect, size: [u16; 2]) -> MousePosition {
    let x = ((position.x - rect.left()) / rect.width() * f32::from(size[0])).floor();
    let y = ((position.y - rect.top()) / rect.height() * f32::from(size[1])).floor();
    MousePosition {
        x: x.clamp(0.0, f32::from(size[0].saturating_sub(1))) as u16,
        y: y.clamp(0.0, f32::from(size[1].saturating_sub(1))) as u16,
    }
}

fn printable(key: Key) -> bool {
    matches!(
        key,
        Key::A
            | Key::B
            | Key::C
            | Key::D
            | Key::E
            | Key::F
            | Key::G
            | Key::H
            | Key::I
            | Key::J
            | Key::K
            | Key::L
            | Key::M
            | Key::N
            | Key::O
            | Key::P
            | Key::Q
            | Key::R
            | Key::S
            | Key::T
            | Key::U
            | Key::V
            | Key::W
            | Key::X
            | Key::Y
            | Key::Z
            | Key::Num0
            | Key::Num1
            | Key::Num2
            | Key::Num3
            | Key::Num4
            | Key::Num5
            | Key::Num6
            | Key::Num7
            | Key::Num8
            | Key::Num9
            | Key::Space
            | Key::Colon
            | Key::Comma
            | Key::Backslash
            | Key::Slash
            | Key::Pipe
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::OpenBracket
            | Key::CloseBracket
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
            | Key::Backtick
            | Key::Minus
            | Key::Period
            | Key::Plus
            | Key::Equals
            | Key::Semicolon
            | Key::Quote
    )
}

fn scancode(key: Key) -> Option<Scancode> {
    Some(Scancode::from_u16(match key {
        Key::Escape => 0x01,
        Key::Num1 => 0x02,
        Key::Num2 => 0x03,
        Key::Num3 => 0x04,
        Key::Num4 => 0x05,
        Key::Num5 => 0x06,
        Key::Num6 => 0x07,
        Key::Num7 => 0x08,
        Key::Num8 => 0x09,
        Key::Num9 => 0x0a,
        Key::Num0 => 0x0b,
        Key::Minus => 0x0c,
        Key::Equals | Key::Plus => 0x0d,
        Key::Backspace => 0x0e,
        Key::Tab => 0x0f,
        Key::Q => 0x10,
        Key::W => 0x11,
        Key::E => 0x12,
        Key::R => 0x13,
        Key::T => 0x14,
        Key::Y => 0x15,
        Key::U => 0x16,
        Key::I => 0x17,
        Key::O => 0x18,
        Key::P => 0x19,
        Key::OpenBracket => 0x1a,
        Key::CloseBracket => 0x1b,
        Key::Enter => 0x1c,
        Key::A => 0x1e,
        Key::S => 0x1f,
        Key::D => 0x20,
        Key::F => 0x21,
        Key::G => 0x22,
        Key::H => 0x23,
        Key::J => 0x24,
        Key::K => 0x25,
        Key::L => 0x26,
        Key::Semicolon | Key::Colon => 0x27,
        Key::Quote => 0x28,
        Key::Backtick => 0x29,
        Key::Backslash | Key::Pipe => 0x2b,
        Key::Z => 0x2c,
        Key::X => 0x2d,
        Key::C => 0x2e,
        Key::V => 0x2f,
        Key::B => 0x30,
        Key::N => 0x31,
        Key::M => 0x32,
        Key::Comma => 0x33,
        Key::Period => 0x34,
        Key::Slash | Key::Questionmark => 0x35,
        Key::Space => 0x39,
        Key::F1 => 0x3b,
        Key::F2 => 0x3c,
        Key::F3 => 0x3d,
        Key::F4 => 0x3e,
        Key::F5 => 0x3f,
        Key::F6 => 0x40,
        Key::F7 => 0x41,
        Key::F8 => 0x42,
        Key::F9 => 0x43,
        Key::F10 => 0x44,
        Key::F11 => 0x57,
        Key::F12 => 0x58,
        Key::Home => 0xe047,
        Key::ArrowUp => 0xe048,
        Key::PageUp => 0xe049,
        Key::ArrowLeft => 0xe04b,
        Key::ArrowRight => 0xe04d,
        Key::End => 0xe04f,
        Key::ArrowDown => 0xe050,
        Key::PageDown => 0xe051,
        Key::Insert => 0xe052,
        Key::Delete => 0xe053,
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp::pdu::input::fast_path::KeyboardFlags;

    #[test]
    fn delayed_clipboard_paste_restores_held_modifiers() {
        let mut state = ShortcutState::default();
        state.observe(&[
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1d),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2a),
        ]);
        let events = state.paste();
        assert_eq!(events.len(), 8);
        assert!(
            matches!(events[0],FastPathInputEvent::KeyboardEvent(flags,0x1d) if flags.contains(KeyboardFlags::RELEASE))
        );
        assert!(
            matches!(events[7],FastPathInputEvent::KeyboardEvent(flags,0x2a) if flags.is_empty())
        );
    }

    #[test]
    fn mac_command_shortcuts_use_control_and_layout_shortcuts_keep_physical_keys() {
        let mut input = Input::default();
        let modifiers = Modifiers {
            mac_cmd: true,
            command: true,
            ..Modifiers::NONE
        };
        let events = input.translate(
            &[Event::Key {
                key: Key::Z,
                physical_key: Some(Key::Y),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            modifiers,
            Rect::EVERYTHING,
            [640, 480],
        );
        assert!(events.iter().any(|event|matches!(event,FastPathInputEvent::KeyboardEvent(flags,0x1d) if flags.is_empty())));
        assert!(events.iter().any(|event|matches!(event,FastPathInputEvent::KeyboardEvent(flags,0x15) if flags.is_empty())));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, FastPathInputEvent::KeyboardEvent(_, 0x5b)))
        );
    }

    #[test]
    fn pointer_mapping_accounts_for_fit_and_clamps_edges() {
        let rect = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 450.0));
        assert_eq!(
            remote_position(egui::pos2(500.0, 275.0), rect, [1600, 900]),
            MousePosition { x: 800, y: 450 }
        );
        assert_eq!(
            remote_position(egui::pos2(-10.0, 900.0), rect, [1600, 900]),
            MousePosition { x: 0, y: 899 }
        );
    }

    #[test]
    fn unicode_input_is_not_sent_twice_as_scancodes() {
        let mut input = Input::default();
        let events = input.translate(
            &[
                Event::Key {
                    key: Key::A,
                    physical_key: Some(Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                Event::Text("a".into()),
            ],
            Modifiers::NONE,
            Rect::EVERYTHING,
            [1600, 900],
        );
        assert_eq!(events.len(), 2);
        assert!(
            matches!(events[0], FastPathInputEvent::UnicodeKeyboardEvent(flags, 97) if flags.is_empty())
        );
        assert!(
            matches!(events[1], FastPathInputEvent::UnicodeKeyboardEvent(flags, 97) if flags == KeyboardFlags::RELEASE)
        );
    }

    #[test]
    fn focus_loss_releases_modifiers_and_buttons_once() {
        let mut input = Input::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 450.0));
        input.translate(
            &[Event::PointerButton {
                pos: egui::pos2(2.0, 2.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::CTRL,
            }],
            Modifiers::CTRL,
            rect,
            [1600, 900],
        );
        let released = input.release();
        assert_eq!(released.len(), 2);
        assert!(input.release().is_empty());
    }

    #[test]
    fn shortcut_key_releases_after_control_was_released_first() {
        let mut input = Input::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 450.0));
        input.translate(
            &[Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }],
            Modifiers::CTRL,
            rect,
            [1600, 900],
        );
        let released = input.translate(
            &[Event::Key {
                key: Key::A,
                physical_key: Some(Key::A),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            Modifiers::NONE,
            rect,
            [1600, 900],
        );
        assert!(released.iter().any(|event| matches!(event,
            FastPathInputEvent::KeyboardEvent(flags, 0x1e) if *flags == KeyboardFlags::RELEASE)));
        assert!(input.release().is_empty());
    }
}
