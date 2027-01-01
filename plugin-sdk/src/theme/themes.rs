//! The built-in themes, as the tables the palette reads.
//!
//! Each table is complete: twenty role tones, fourteen code tones, and the page
//! the theme paints, if it paints one. `dark` and `light` are the neonchalk
//! scheme on the two backgrounds it was drawn for. The two high-contrast themes
//! keep those hues and move each one until text holds 7:1 against the page, the
//! band, and the selected row (faint metadata holds 4.5:1). `ansi` carries no
//! exact tones of its own: it asks the terminal for its sixteen slots on every
//! terminal, so the user's terminal scheme decides every hue.

use super::{Ground, Rgb};

/// One theme's tones, before it is given a name a caller can change.
pub(super) struct Table {
    pub(super) name: &'static str,
    pub(super) ground: Ground,
    pub(super) slots_only: bool,
    pub(super) page: Option<Rgb>,
    /// Prose, Dim, Faint, Accent, User, Queued, Steer, Alert, Warn, Heading, Key,
    /// Paste, Agent, ClaudeCode, Codex, Workflow, Session, GithubOpen, GithubMerged, GithubClosed, Shell, Band, Selected,
    /// in that order.
    pub(super) roles: [Rgb; 23],
    /// Keyword, String, Function, Variable, Comment, Delimiter, Type, Constant,
    /// Regex, Special, PreProc, Error, Title, Normal, in that order.
    pub(super) code: [Rgb; 14],
}

const fn rgb(hex: u32) -> Rgb {
    ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The neonchalk scheme on the editor's own background.
pub(super) const DARK: Table = Table {
    name: "dark",
    ground: Ground::Dark,
    slots_only: false,
    page: Some(rgb(0x17_15_1c)),
    roles: [
        rgb(0xe8_e8_e8), // prose
        rgb(0x98_98_98), // dim
        rgb(0x75_75_75), // faint
        rgb(0x49_c0_b6), // accent
        rgb(0x82_cb_4d), // user
        rgb(0xff_8c_00), // queued
        rgb(0x24_ad_ff), // steer
        rgb(0xff_50_50), // alert
        rgb(0xe0_b0_50), // warn
        rgb(0x70_b9_50), // heading
        rgb(0x7e_d9_57), // key
        rgb(0xc3_b8_dc), // paste
        rgb(0xb5_8b_ff), // agent
        rgb(0xd9_77_57), // claude code
        rgb(0x7a_9d_ff), // codex
        rgb(0x5d_5b_ff), // workflow
        rgb(0xf0_8b_b8), // session
        rgb(0x3f_b9_50), // github open
        rgb(0xa3_71_f7), // github merged
        rgb(0xf8_51_49), // github closed
        rgb(0xff_9d_2e), // shell
        // The band groups a turn; it is not a surface competing with the words on
        // it. Half a step off the page is all it takes to read as one region, and
        // the smaller step is what keeps dim metadata legible on it.
        rgb(0x23_1f_29), // band
        rgb(0x2f_29_3a), // selected
    ],
    code: [
        rgb(0xda_0c_aa), // keyword
        rgb(0xe8_21_2f), // string
        rgb(0x02_a7_ff), // function
        rgb(0x82_cb_4d), // variable
        rgb(0x41_b6_45), // comment
        rgb(0xdd_dd_dd), // delimiter
        rgb(0x49_c0_b6), // type
        rgb(0x72_64_ce), // constant
        rgb(0x49_c0_b6), // regex
        rgb(0x36_4d_ed), // special
        rgb(0x75_75_75), // preproc
        rgb(0xff_50_50), // error
        rgb(0x70_b9_50), // title
        rgb(0xe8_e8_e8), // normal
    ],
};

/// The same roles re-derived for paper, because an ink that reads on the dark
/// page does not read on `#fdf6e3`.
///
/// The two greens and the orange are the brief's; the rest are the dark tones
/// mixed toward the paper until each holds 4.5:1 against it. The code tones are
/// the dark ones with their linear-light luminance scaled down until each holds
/// 4.6:1 against the page (a step above the floor, because eight bits a channel
/// can take a hair off a ratio that was solved exactly); a test recomputes them.
pub(super) const LIGHT: Table = Table {
    name: "light",
    ground: Ground::Paper,
    slots_only: false,
    page: Some(rgb(0xfd_f6_e3)),
    roles: [
        rgb(0x20_1d_26), // prose
        rgb(0x5f_5a_66), // dim
        rgb(0x6f_6a_63), // faint
        rgb(0x17_75_6c), // accent
        rgb(0x2f_6e_1c), // user
        rgb(0xa8_47_00), // queued
        rgb(0x0d_5f_8f), // steer
        rgb(0xb3_26_1e), // alert
        rgb(0x7d_5c_0a), // warn
        rgb(0x44_6c_1d), // heading
        rgb(0x33_70_1c), // key
        rgb(0x6d_62_87), // paste
        rgb(0x7d_3f_b5), // agent
        rgb(0xb0_4a_28), // claude code
        rgb(0x39_41_ff), // codex
        rgb(0x1f_1a_a8), // workflow
        rgb(0xa8_32_6f), // session
        rgb(0x1a_7f_37), // github open
        rgb(0x82_50_df), // github merged
        rgb(0xcf_22_2e), // github closed
        rgb(0x9e_47_00), // shell
        rgb(0xf7_f1_e1), // band
        rgb(0xef_e5_cd), // selected
    ],
    code: [
        rgb(0xcf_0b_a2), // keyword
        rgb(0xdb_1e_2c), // string
        rgb(0x01_75_b5), // function
        rgb(0x4d_7c_2c), // variable
        rgb(0x2b_80_2e), // comment
        rgb(0x70_70_70), // delimiter
        rgb(0x2c_7c_75), // type
        rgb(0x6f_61_c9), // constant
        rgb(0x2c_7c_75), // regex
        rgb(0x36_4d_ed), // special
        rgb(0x70_70_70), // preproc
        rgb(0xc9_3d_3d), // error
        rgb(0x4a_7c_33), // title
        rgb(0x70_70_70), // normal
    ],
};

/// Pure black, with every hue lightened until text holds 7:1 on the page, the
/// band, and the selected row.
pub(super) const DARK_HIGH_CONTRAST: Table = Table {
    name: "dark-high-contrast",
    ground: Ground::Dark,
    slots_only: false,
    page: Some(rgb(0x00_00_00)),
    roles: [
        rgb(0xff_ff_ff), // prose
        rgb(0xb9_b9_b9), // dim
        rgb(0x94_94_94), // faint
        rgb(0x6f_c8_bf), // accent
        rgb(0x84_cc_51), // user
        rgb(0xff_a3_68), // queued
        rgb(0x7d_be_ff), // steer
        rgb(0xff_9f_9f), // alert
        rgb(0xe1_b2_56), // warn
        rgb(0x94_c7_83), // heading
        rgb(0x8c_f0_9e), // key
        rgb(0xd0_c6_e6), // paste
        rgb(0xd0_ad_ff), // agent
        rgb(0xff_b5_9a), // claude code
        rgb(0xb3_c7_ff), // codex
        rgb(0xb3_b3_ff), // workflow
        rgb(0xff_ad_d2), // session
        rgb(0x2b_d8_53), // github open
        rgb(0xd3_ab_ff), // github merged
        rgb(0xff_a1_9f), // github closed
        rgb(0xff_b1_5c), // shell
        rgb(0x15_15_15), // band
        rgb(0x2a_2a_2a), // selected
    ],
    code: [
        rgb(0xe1_72_bb), // keyword
        rgb(0xec_74_77), // string
        rgb(0x02_a7_ff), // function
        rgb(0x82_cb_4d), // variable
        rgb(0x41_b6_45), // comment
        rgb(0xdd_dd_dd), // delimiter
        rgb(0x49_c0_b6), // type
        rgb(0x98_90_d8), // constant
        rgb(0x49_c0_b6), // regex
        rgb(0x88_90_f1), // special
        rgb(0x99_99_99), // preproc
        rgb(0xff_65_65), // error
        rgb(0x70_b9_50), // title
        rgb(0xff_ff_ff), // normal
    ],
};

/// Pure white, with every hue darkened until text holds 7:1 on the page, the
/// band, and the selected row.
pub(super) const LIGHT_HIGH_CONTRAST: Table = Table {
    name: "light-high-contrast",
    ground: Ground::Paper,
    slots_only: false,
    page: Some(rgb(0xff_ff_ff)),
    roles: [
        rgb(0x00_00_00), // prose
        rgb(0x40_40_40), // dim
        rgb(0x5c_5c_5c), // faint
        rgb(0x16_47_43), // accent
        rgb(0x2b4716),   // user, ungrouped: a trailing `_16` reads as an i16 suffix
        rgb(0x64_34_00), // queued
        rgb(0x00_43_6b), // steer
        rgb(0x77_21_21), // alert
        rgb(0x51_3d_17), // warn
        rgb(0x29_48_1b), // heading
        rgb(0x0f_4d_24), // key
        rgb(0x3f_3a_52), // paste
        rgb(0x45_18_6f), // agent
        rgb(0x70_28_10), // claude code
        rgb(0x1f_24_b8), // codex
        rgb(0x15_10_8a), // workflow
        rgb(0x7a_10_48), // session
        rgb(0x02_4c_1a), // github open
        rgb(0x51_25_98), // github merged
        rgb(0x86_06_1d), // github closed
        rgb(0x6b_2d_00), // shell
        rgb(0xf0_f0_f0), // band
        rgb(0xd9_d9_d9), // selected
    ],
    code: [
        rgb(0xa2_06_7e), // keyword
        rgb(0xab_15_20), // string
        rgb(0x01_5a_8d), // function
        rgb(0x3b_5f_20), // variable
        rgb(0x20_63_22), // comment
        rgb(0x56_56_56), // delimiter
        rgb(0x20_5f_5a), // type
        rgb(0x55_4a_9d), // constant
        rgb(0x20_5f_5a), // regex
        rgb(0x2f_43_d3), // special
        rgb(0x56_56_56), // preproc
        rgb(0x9d_2e_2e), // error
        rgb(0x38_60_26), // title
        rgb(0x00_00_00), // normal
    ],
};

/// The terminal's own sixteen colours, and nothing painted behind them.
///
/// The exact tones here are never drawn: `slots_only` sends every role and every
/// code group to the slot it belongs to, on a terminal with 24-bit colour too.
/// They are the dark tables so that a caller reading a tone from this theme
/// still gets a colour rather than a hole.
pub(super) const ANSI: Table = Table {
    name: "ansi",
    ground: Ground::Dark,
    slots_only: true,
    page: None,
    roles: DARK.roles,
    code: DARK.code,
};
