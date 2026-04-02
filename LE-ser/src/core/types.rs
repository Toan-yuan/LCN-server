use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PixelFormat {
    Bgra,
    Rgba,
    Nv12,
    Yuv420p,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: i32,
    pub name: String,
    pub resolution: Resolution,
    pub is_primary: bool,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Default)]
pub struct CursorInfo {
    pub x: f32,
    pub y: f32,
    pub visible: bool,
    pub shape_id: u32,
    pub bitmap: Vec<u8>,
    pub bitmap_width: u32,
    pub bitmap_height: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub name: String,
    pub ip: String,
    pub port: u16,
    pub os: String,
    pub host_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Authenticating,
    Connected,
    Error,
}

impl Default for ConnectionState {
    fn default() -> Self {
        Self::Disconnected
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEventType {
    MouseMove,
    MouseButton,
    MouseScroll,
    KeyDown,
    KeyUp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputEvent {
    pub event_type: InputEventType,
    pub timestamp_us: i64,
    pub mouse_x: f32,
    pub mouse_y: f32,
    pub button: u8,
    pub button_down: bool,
    pub scroll_dx: i16,
    pub scroll_dy: i16,
    pub scancode: u32,
    pub modifiers: u16,
}
