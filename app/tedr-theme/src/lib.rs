pub const SIDEBAR: f32 = 260.;
pub const BODY: f32 = 15.;
pub const CONTENT_MAX: f32 = 720.;
pub const INSET: f32 = 16.;
pub const PANEL_RADIUS: f32 = 20.;
pub const SECONDARY: f32 = 13.;
pub const TOOL: f32 = 32.;
pub const CHIP: f32 = 28.;
pub const BUBBLE: u32 = 0xf3f4f6;
pub const SIDE: u32 = 0xf8f9fa;
pub const ACTIVE: u32 = 0xebedef;
pub const BLUE: u32 = 0x4169ed;
pub const LINE: f32 = 24.;
#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: u32,
    pub sidebar: u32,
    pub selected: u32,
    pub hover: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub online: u32,
    pub warning: u32,
    pub border: u32,
}
