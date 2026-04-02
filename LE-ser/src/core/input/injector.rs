use crate::core::types::{InputEvent, InputEventType};
use anyhow::Result;
use enigo::{
    Axis, Button, Coordinate, Direction, Enigo, Keyboard, Mouse, Settings as EnigoSettings,
};
use tracing::{debug, info};

const UNICODE_FLAG: u32 = 0x10000;

pub struct InputInjector {
    enigo: Option<Enigo>,
    screen_width: u32,
    screen_height: u32,
}

impl InputInjector {
    pub fn new() -> Self {
        Self {
            enigo: None,
            screen_width: 1920,
            screen_height: 1080,
        }
    }

    pub fn initialize(&mut self, screen_width: u32, screen_height: u32) -> Result<()> {
        self.screen_width = screen_width;
        self.screen_height = screen_height;

        let settings = EnigoSettings::default();
        let enigo = Enigo::new(&settings).map_err(|e| anyhow::anyhow!("enigo init: {:?}", e))?;
        self.enigo = Some(enigo);

        info!(
            "Input injector initialized: {}x{}",
            screen_width, screen_height
        );
        Ok(())
    }

    pub fn inject(&mut self, event: &InputEvent) {
        let Some(enigo) = self.enigo.as_mut() else {
            return;
        };

        match event.event_type {
            InputEventType::MouseMove => {
                let mx = event.mouse_x.clamp(0.0, 1.0);
                let my = event.mouse_y.clamp(0.0, 1.0);
                let x = (mx * self.screen_width as f32) as i32;
                let y = (my * self.screen_height as f32) as i32;
                if let Err(e) = enigo.move_mouse(x, y, Coordinate::Abs) {
                    debug!("Mouse move error: {:?}", e);
                }
            }
            InputEventType::MouseButton => {
                let button = match event.button {
                    0 => Button::Left,
                    1 => Button::Middle,
                    2 => Button::Right,
                    _ => return,
                };
                let dir = if event.button_down {
                    Direction::Press
                } else {
                    Direction::Release
                };
                if let Err(e) = enigo.button(button, dir) {
                    debug!("Mouse button error: {:?}", e);
                }
            }
            InputEventType::MouseScroll => {
                if event.scroll_dy != 0 {
                    if let Err(e) = enigo.scroll(event.scroll_dy as i32, Axis::Vertical) {
                        debug!("Scroll error: {:?}", e);
                    }
                }
                if event.scroll_dx != 0 {
                    if let Err(e) = enigo.scroll(event.scroll_dx as i32, Axis::Horizontal) {
                        debug!("Scroll H error: {:?}", e);
                    }
                }
            }
            InputEventType::KeyDown => {
                if event.scancode & UNICODE_FLAG != 0 {
                    let ch = char::from_u32(event.scancode & !UNICODE_FLAG);
                    if let Some(c) = ch {
                        if let Err(e) = enigo.text(&c.to_string()) {
                            debug!("Unicode text input error: {:?}", e);
                        }
                    }
                    return;
                }

                apply_modifiers(enigo, event.modifiers, true);

                if let Some(key) = scancode_to_enigo_key(event.scancode) {
                    if let Err(e) = enigo.key(key, Direction::Press) {
                        debug!("Key down error: {:?}", e);
                    }
                }
            }
            InputEventType::KeyUp => {
                if event.scancode & UNICODE_FLAG != 0 {
                    return;
                }

                if let Some(key) = scancode_to_enigo_key(event.scancode) {
                    if let Err(e) = enigo.key(key, Direction::Release) {
                        debug!("Key up error: {:?}", e);
                    }
                }

                apply_modifiers(enigo, event.modifiers, false);
            }
        }
    }

    pub fn update_screen_size(&mut self, width: u32, height: u32) {
        self.screen_width = width;
        self.screen_height = height;
    }

    #[allow(dead_code)]
    pub fn shutdown(&mut self) {
        self.enigo = None;
        info!("Input injector shut down");
    }
}

fn apply_modifiers(enigo: &mut Enigo, mod_bits: u16, press: bool) {
    let dir = if press {
        Direction::Press
    } else {
        Direction::Release
    };

    if press {
        if mod_bits & 1 != 0 { let _ = enigo.key(enigo::Key::Shift, dir); }
        if mod_bits & 2 != 0 { let _ = enigo.key(enigo::Key::Control, dir); }
        if mod_bits & 4 != 0 { let _ = enigo.key(enigo::Key::Alt, dir); }
        if mod_bits & 8 != 0 { let _ = enigo.key(enigo::Key::Meta, dir); }
    } else {
        if mod_bits & 8 != 0 { let _ = enigo.key(enigo::Key::Meta, dir); }
        if mod_bits & 4 != 0 { let _ = enigo.key(enigo::Key::Alt, dir); }
        if mod_bits & 2 != 0 { let _ = enigo.key(enigo::Key::Control, dir); }
        if mod_bits & 1 != 0 { let _ = enigo.key(enigo::Key::Shift, dir); }
    }
}

fn scancode_to_enigo_key(scancode: u32) -> Option<enigo::Key> {
    use enigo::Key;
    match scancode {
        1 => Some(Key::Escape),
        14 => Some(Key::Backspace),
        15 => Some(Key::Tab),
        28 => Some(Key::Return),
        29 => Some(Key::Control),
        42 | 54 => Some(Key::Shift),
        56 => Some(Key::Alt),
        57 => Some(Key::Space),
        58 => Some(Key::CapsLock),

        2 => Some(Key::Unicode('1')),
        3 => Some(Key::Unicode('2')),
        4 => Some(Key::Unicode('3')),
        5 => Some(Key::Unicode('4')),
        6 => Some(Key::Unicode('5')),
        7 => Some(Key::Unicode('6')),
        8 => Some(Key::Unicode('7')),
        9 => Some(Key::Unicode('8')),
        10 => Some(Key::Unicode('9')),
        11 => Some(Key::Unicode('0')),
        12 => Some(Key::Unicode('-')),
        13 => Some(Key::Unicode('=')),

        16 => Some(Key::Unicode('q')),
        17 => Some(Key::Unicode('w')),
        18 => Some(Key::Unicode('e')),
        19 => Some(Key::Unicode('r')),
        20 => Some(Key::Unicode('t')),
        21 => Some(Key::Unicode('y')),
        22 => Some(Key::Unicode('u')),
        23 => Some(Key::Unicode('i')),
        24 => Some(Key::Unicode('o')),
        25 => Some(Key::Unicode('p')),
        26 => Some(Key::Unicode('[')),
        27 => Some(Key::Unicode(']')),
        30 => Some(Key::Unicode('a')),
        31 => Some(Key::Unicode('s')),
        32 => Some(Key::Unicode('d')),
        33 => Some(Key::Unicode('f')),
        34 => Some(Key::Unicode('g')),
        35 => Some(Key::Unicode('h')),
        36 => Some(Key::Unicode('j')),
        37 => Some(Key::Unicode('k')),
        38 => Some(Key::Unicode('l')),
        39 => Some(Key::Unicode(';')),
        40 => Some(Key::Unicode('\'')),
        41 => Some(Key::Unicode('`')),
        43 => Some(Key::Unicode('\\')),
        44 => Some(Key::Unicode('z')),
        45 => Some(Key::Unicode('x')),
        46 => Some(Key::Unicode('c')),
        47 => Some(Key::Unicode('v')),
        48 => Some(Key::Unicode('b')),
        49 => Some(Key::Unicode('n')),
        50 => Some(Key::Unicode('m')),
        51 => Some(Key::Unicode(',')),
        52 => Some(Key::Unicode('.')),
        53 => Some(Key::Unicode('/')),

        59 => Some(Key::F1),
        60 => Some(Key::F2),
        61 => Some(Key::F3),
        62 => Some(Key::F4),
        63 => Some(Key::F5),
        64 => Some(Key::F6),
        65 => Some(Key::F7),
        66 => Some(Key::F8),
        67 => Some(Key::F9),
        68 => Some(Key::F10),
        87 => Some(Key::F11),
        88 => Some(Key::F12),
        100 => Some(Key::F13),
        101 => Some(Key::F14),
        102 => Some(Key::F15),
        103 => Some(Key::F16),
        104 => Some(Key::F17),
        105 => Some(Key::F18),
        106 => Some(Key::F19),
        107 => Some(Key::F20),

        69 => Some(Key::Other(0x90)),
        71 => Some(Key::Home),
        72 => Some(Key::UpArrow),
        73 => Some(Key::PageUp),
        75 => Some(Key::LeftArrow),
        76 => Some(Key::Unicode('5')),
        77 => Some(Key::RightArrow),
        79 => Some(Key::End),
        80 => Some(Key::DownArrow),
        81 => Some(Key::PageDown),
        82 | 338 => Some(Key::Other(0x2D)),
        83 | 339 => Some(Key::Delete),

        55 => Some(Key::Unicode('*')),
        74 => Some(Key::Unicode('-')),
        78 => Some(Key::Unicode('+')),

        _ => {
            tracing::debug!("Unmapped scancode: {}", scancode);
            #[cfg(target_os = "linux")]
            {
                Some(Key::Other(scancode))
            }
            #[cfg(not(target_os = "linux"))]
            {
                None
            }
        }
    }
}
