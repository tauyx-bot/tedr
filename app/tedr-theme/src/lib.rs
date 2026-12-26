pub const SIDEBAR: f32 = 264.;
pub const BODY: f32 = 14.;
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
