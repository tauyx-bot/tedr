pub const SIDEBAR: f32 = 264.;
pub const BODY: f32 = 14.;
pub const LINE: f32 = 24.;
pub const COMPOSER: f32 = 912.;

pub fn terminal_colors(dark: bool) -> [u32; 256] {
    let mut palette = [0; 256];
    palette[..16].copy_from_slice(if dark {
        &[
            0x252830, 0xf07c7c, 0x62c08a, 0xe5a84b, 0x6e97ff, 0xc697eb, 0x54c7cf, 0xc7ccd6,
            0x727988, 0xff9b9b, 0x86dba6, 0xf5c674, 0x97b6ff, 0xdfb8ff, 0x87e6ef, 0xffffff,
        ]
    } else {
        &[
            0x1a1d23, 0xb32d31, 0x197345, 0x905607, 0x2858bd, 0x8637aa, 0x006e7b, 0xc6cbd4,
            0x626873, 0xd14443, 0x23804a, 0xa55f05, 0x365fda, 0x9853b4, 0x008998, 0xf8f9fa,
        ]
    });
    let c = [0, 95, 135, 175, 215, 255];
    for (i, color) in palette[16..232].iter_mut().enumerate() {
        *color = c[i / 36] << 16 | c[i / 6 % 6] << 8 | c[i % 6];
    }
    for (i, color) in palette[232..].iter_mut().enumerate() {
        *color = (8 + i as u32 * 10) * 0x010101;
    }
    palette
}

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

pub const LIGHT: Palette = Palette {
    canvas: 0xffffff,
    sidebar: 0xf8f9fa,
    selected: 0xeceef1,
    hover: 0xf1f2f4,
    text: 0x1a1d23,
    muted: 0x626873,
    accent: 0x4d75f6,
    online: 0x23804a,
    warning: 0x9a5b00,
    border: 0xe1e4ea,
};
pub const DARK: Palette = Palette {
    canvas: 0x17181a,
    sidebar: 0x1d1e21,
    selected: 0x30343d,
    hover: 0x2a2c31,
    text: 0xecedef,
    muted: 0xa9aeb8,
    accent: 0x6e97ff,
    online: 0x62c08a,
    warning: 0xe5a84b,
    border: 0x393c42,
};
