//! Built-in terminal themes. Colour values follow each scheme's published
//! palette (16-colour ANSI variant).

use super::palette::{Rgb, TerminalTheme};

#[allow(clippy::too_many_arguments)]
fn t(
    id: &str,
    name: &str,
    bg: u32,
    fg: u32,
    cursor: u32,
    sel: u32,
    ansi: [u32; 16],
) -> TerminalTheme {
    TerminalTheme {
        id: id.into(),
        name: name.into(),
        author: None,
        background: Rgb::from_hex(bg),
        foreground: Rgb::from_hex(fg),
        cursor: Some(Rgb::from_hex(cursor)),
        cursor_text: Some(Rgb::from_hex(bg)),
        selection_background: Some(Rgb::from_hex(sel)),
        selection_foreground: None,
        ansi: ansi.map(Rgb::from_hex),
    }
}

/// All built-in themes; the first one is the application default.
pub fn builtin_themes() -> Vec<TerminalTheme> {
    vec![
        t(
            "rustermx-dark",
            "RustermX Dark",
            0x1a1b1e,
            0xd6d6d9,
            0xc8a96a,
            0x3a3b41,
            [
                0x26272b, 0xc9776f, 0x8fb38a, 0xc9a45c, 0x7f9bb8, 0xa88bb5, 0x79aaa6, 0xc4c4c8,
                0x5c5d64, 0xd98d85, 0xa3c49e, 0xd8b673, 0x97b0c8, 0xbca0c7, 0x93bdb9, 0xececee,
            ],
        ),
        t(
            "rustermx-light",
            "RustermX Light",
            0xfafafa,
            0x2a2a2e,
            0x8a6516,
            0xdcdce0,
            [
                0x2a2a2e, 0xa8463d, 0x3f7f4a, 0x8a6516, 0x3d6a96, 0x7d4f8c, 0x2f7a76, 0xbdbdc2,
                0x6c6c74, 0xbf5a50, 0x4f915a, 0x9e7623, 0x4f7eab, 0x9061a0, 0x3d8d88, 0xe4e4e7,
            ],
        ),
        t(
            "dracula",
            "Dracula",
            0x282a36,
            0xf8f8f2,
            0xf8f8f2,
            0x44475a,
            [
                0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
                0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
            ],
        ),
        t(
            "nord",
            "Nord",
            0x2e3440,
            0xd8dee9,
            0xd8dee9,
            0x434c5e,
            [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
                0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
            ],
        ),
        t(
            "one-dark",
            "One Dark",
            0x282c34,
            0xabb2bf,
            0x528bff,
            0x3e4451,
            [
                0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf,
                0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
            ],
        ),
        t(
            "one-light",
            "One Light",
            0xfafafa,
            0x383a42,
            0x526fff,
            0xe5e5e6,
            [
                0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x4078f2, 0xa626a4, 0x0184bc, 0xa0a1a7,
                0x4f525e, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
            ],
        ),
        t(
            "monokai",
            "Monokai",
            0x272822,
            0xf8f8f2,
            0xf8f8f0,
            0x49483e,
            [
                0x272822, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf8f8f2,
                0x75715e, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf9f8f5,
            ],
        ),
        t(
            "solarized-dark",
            "Solarized Dark",
            0x002b36,
            0x839496,
            0x93a1a1,
            0x073642,
            [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ],
        ),
        t(
            "solarized-light",
            "Solarized Light",
            0xfdf6e3,
            0x657b83,
            0x586e75,
            0xeee8d5,
            [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
                0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
            ],
        ),
        t(
            "gruvbox-dark",
            "Gruvbox Dark",
            0x282828,
            0xebdbb2,
            0xebdbb2,
            0x504945,
            [
                0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
                0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
        ),
        t(
            "gruvbox-light",
            "Gruvbox Light",
            0xfbf1c7,
            0x3c3836,
            0x3c3836,
            0xd5c4a1,
            [
                0xfbf1c7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
                0x928374, 0x9d0006, 0x79740e, 0xb57614, 0x076678, 0x8f3f71, 0x427b58, 0x3c3836,
            ],
        ),
        t(
            "tokyo-night",
            "Tokyo Night",
            0x1a1b26,
            0xc0caf5,
            0xc0caf5,
            0x283457,
            [
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            ],
        ),
        t(
            "tokyo-night-storm",
            "Tokyo Night Storm",
            0x24283b,
            0xc0caf5,
            0xc0caf5,
            0x364a82,
            [
                0x1d202f, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
                0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
            ],
        ),
        t(
            "catppuccin-mocha",
            "Catppuccin Mocha",
            0x1e1e2e,
            0xcdd6f4,
            0xf5e0dc,
            0x585b70,
            [
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
                0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
            ],
        ),
        t(
            "catppuccin-latte",
            "Catppuccin Latte",
            0xeff1f5,
            0x4c4f69,
            0xdc8a78,
            0xacb0be,
            [
                0x5c5f77, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xacb0be,
                0x6c6f85, 0xd20f39, 0x40a02b, 0xdf8e1d, 0x1e66f5, 0xea76cb, 0x179299, 0xbcc0cc,
            ],
        ),
        t(
            "github-dark",
            "GitHub Dark",
            0x0d1117,
            0xc9d1d9,
            0x58a6ff,
            0x264f78,
            [
                0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xb1bac4,
                0x6e7681, 0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xf0f6fc,
            ],
        ),
        t(
            "github-light",
            "GitHub Light",
            0xffffff,
            0x24292f,
            0x0969da,
            0xc8e1ff,
            [
                0x24292f, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781,
                0x57606a, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f,
            ],
        ),
        t(
            "everforest-dark",
            "Everforest Dark",
            0x2d353b,
            0xd3c6aa,
            0xd3c6aa,
            0x475258,
            [
                0x343f44, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
                0x868d80, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
            ],
        ),
        t(
            "everforest-light",
            "Everforest Light",
            0xfdf6e3,
            0x5c6a72,
            0x5c6a72,
            0xe6e2cc,
            [
                0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xdfddc8,
                0x939f91, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0x5c6a72,
            ],
        ),
        t(
            "rose-pine",
            "Rosé Pine",
            0x191724,
            0xe0def4,
            0x524f67,
            0x403d52,
            [
                0x26233a, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
                0x6e6a86, 0xeb6f92, 0x31748f, 0xf6c177, 0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xe0def4,
            ],
        ),
        t(
            "kanagawa",
            "Kanagawa",
            0x1f1f28,
            0xdcd7ba,
            0xc8c093,
            0x2d4f67,
            [
                0x16161d, 0xc34043, 0x76946a, 0xc0a36e, 0x7e9cd8, 0x957fb8, 0x6a9589, 0xc8c093,
                0x727169, 0xe82424, 0x98bb6c, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x7aa89f, 0xdcd7ba,
            ],
        ),
        t(
            "matrix",
            "Matrix",
            0x000000,
            0x00ff41,
            0x00ff41,
            0x003b12,
            [
                0x0d0208, 0x1f8f3a, 0x00ff41, 0xa6ff4d, 0x2e8b57, 0x3cb371, 0x66ff99, 0xb3ffb3,
                0x1a3d1a, 0x33cc66, 0x5cff82, 0xccff99, 0x40c070, 0x70e090, 0x99ffbb, 0xe6ffe6,
            ],
        ),
        t(
            "cyberpunk",
            "Cyberpunk",
            0x000b1e,
            0x0abdc6,
            0xea00d9,
            0x133e7c,
            [
                0x123e7c, 0xff0055, 0x00ff9c, 0xfee801, 0x0abdc6, 0xea00d9, 0x00d0ff, 0xd7d7d5,
                0x1c61c2, 0xff3377, 0x5cffbd, 0xfff35c, 0x5ad4ff, 0xff4df0, 0x66e5ff, 0xffffff,
            ],
        ),
        t(
            "iceberg",
            "Iceberg",
            0x161821,
            0xc6c8d1,
            0xc6c8d1,
            0x272c42,
            [
                0x1e2132, 0xe27878, 0xb4be82, 0xe2a478, 0x84a0c6, 0xa093c7, 0x89b8c2, 0xc6c8d1,
                0x6b7089, 0xe98989, 0xc0ca8e, 0xe9b189, 0x91acd1, 0xada0d3, 0x95c4ce, 0xd2d4de,
            ],
        ),
        t(
            "molokai",
            "Molokai",
            0x1b1d1e,
            0xf8f8f2,
            0xf8f8f0,
            0x403d3d,
            [
                0x1b1d1e, 0xf92672, 0x82b414, 0xfd971f, 0x268bd2, 0x8c54fe, 0x56c2d6, 0xccccc6,
                0x505354, 0xff5995, 0xb6e354, 0xfeed6c, 0x62ade3, 0xbfa0fe, 0x94d8e5, 0xf8f8f2,
            ],
        ),
        t(
            "midnight-blue",
            "Midnight Blue",
            0x0f1b33,
            0xd6e2ff,
            0x7aa2ff,
            0x24406e,
            [
                0x0a1222, 0xff6b81, 0x7ee0a1, 0xffd479, 0x6fa8ff, 0xc792ea, 0x5fd7ff, 0xc9d4ec,
                0x3a4c6e, 0xff8fa0, 0x9ff0b8, 0xffe3a3, 0x9cc2ff, 0xdcb3f5, 0x8fe6ff, 0xffffff,
            ],
        ),
        t(
            "high-contrast",
            "High Contrast",
            0x000000,
            0xffffff,
            0xffff00,
            0x0050a0,
            [
                0x000000, 0xff5555, 0x55ff55, 0xffff55, 0x5c9cff, 0xff55ff, 0x55ffff, 0xe5e5e5,
                0x7f7f7f, 0xff8080, 0x80ff80, 0xffff80, 0x99c2ff, 0xff80ff, 0x80ffff, 0xffffff,
            ],
        ),
    ]
}
