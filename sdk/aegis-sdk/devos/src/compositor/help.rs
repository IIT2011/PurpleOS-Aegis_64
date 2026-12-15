//! Built-in Help panel (DEV-OS desktop): a list of short bundled
//! documentation pages about using and building for this system.
//! Opened from the top-bar Help button. Purely in-kernel static
//! content — no files, no network.

use super::cursor::Cursor;
use super::desktop::{clipped_text, text, tile, COLOR_TEXT_MUTED, COLOR_TEXT_PRIMARY};
use super::surface::{Rect, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpState {
    /// None = topic list; Some(i) = open page index into HELP_PAGES.
    pub page: Option<u8>,
}

impl HelpState {
    pub const NEW: Self = Self { page: None };
}

pub const HELP_ROW_TOP: i32 = 68;
pub const HELP_ROW_H: i32 = 34;

pub fn help_row_rect(area: Rect, index: usize) -> Rect {
    Rect::new(
        area.x + 14,
        area.y + HELP_ROW_TOP + index as i32 * HELP_ROW_H,
        area.w - 28,
        28,
    )
}

pub fn help_back_rect(area: Rect) -> Rect {
    Rect::new(area.x + 14, area.bottom() - 40, 96, 28)
}

/// (title, body lines) — keep lines <= 46 chars for the panel width.
pub const HELP_PAGES: &[(&str, &[&str])] = &[
    (
        "Getting started",
        &[
            "Welcome to the Purple OS dev desktop.",
            "This is a development build (watermark,",
            "bottom-right) — not for daily use.",
            "No PIN enrollment in dev builds: the",
            "desktop opens straight away.",
            "Terminal is preinstalled — find it in",
            "the dock, or run: launch terminal",
            "Apps you compile are staged for zyrix",
            "install (see \"Installing apps\").",
        ],
    ),
    (
        "Installing apps (zyrix)",
        &[
            "Compiled bundles wait in your home:",
            "/Users/User/DevApps/<id>.apapplication",
            "In the shell (serial pane or terminal):",
            "  zyrix list          staged + installed",
            "  zyrix install <id>  install offline",
            "  launch <id>         start the app",
            "Installed apps persist across reboots",
            "(they live in ~/A slots + index).",
            "Only terminal is preinstalled for you.",
        ],
    ),
    (
        "Shell & serial",
        &[
            "The shell runs on serial (Studio pane)",
            "and mirrored in the guest terminal app.",
            "Useful commands:",
            "  help            command list",
            "  dir / ls        list files",
            "  tasks           running tasks table",
            "  zyrix list      staged/installed apps",
            "  launch <id>     start an app",
            "  echo hi         print text",
            "Keys typed in the guest window go to the",
            "focused app; serial goes to the shell.",
        ],
    ),
    (
        "Keyboard shortcuts",
        &[
            "Alt+Space        Applications launcher",
            "Alt+Tab          Next window",
            "Alt+Shift+Tab    Previous window",
            "Ctrl+Alt+O       Overview",
            "Ctrl+Alt+N       Notifications",
            "Ctrl+Alt+V       Clipboard history",
            "Ctrl+Alt+F       Focus mode",
            "Ctrl+Alt+S       Screenshot",
            "Ctrl+Alt+L       Lock session",
            "Esc               Close panel / release",
            "                    guest keyboard focus",
        ],
    ),
    (
        "Building apps",
        &[
            "On your PC, in Purple Studio:",
            "  1. Open your app project",
            "  2. Compile to Dev OS image",
            "     (stages the bundle; terminal is",
            "      always baked in preinstalled)",
            "  3. Boot Dev OS",
            "  4. zyrix install <id>, launch <id>",
            "Tick \"also pre-install\" only if you want",
            "the app auto-registered at boot (--embed).",
        ],
    ),
    (
        "Debugger",
        &[
            "The Debug button (top bar) opens it.",
            "It lists kernel tasks: id, name, state,",
            "priority and CPU. Click a task to select",
            "it, then Kill / Suspend / Resume.",
            "Below, the kernel event tail streams",
            "live (spawn/exit/fs/net/audit).",
            "Type in the watch field to filter events",
            "by kind or label — your watchpoints.",
            "Ending the shell/compositor tasks is",
            "refused by the kernel where unsafe.",
        ],
    ),
    (
        "Troubleshooting",
        &[
            "No input in guest? Click the display",
            "first (violet border = focused), Esc",
            "or a click outside releases it.",
            "App missing from zyrix list? Compile",
            "it first, then reboot the Dev OS.",
            "launch says not installed? Run:",
            "  zyrix install <id>",
            "Display frozen? Stop QEMU in Studio,",
            "then Boot again. Serial keeps working",
            "independently of the display.",
        ],
    ),
];

pub fn render_help(target: &mut Surface, area: Rect, state: HelpState, cursor: &Cursor) {
    let hover = |rect: Rect| rect.contains(cursor.x, cursor.y);
    match state.page {
        None => {
            text(target, area.x + 16, area.y + 14, "Help & documentation", COLOR_TEXT_PRIMARY, true);
            text(
                target,
                area.x + 16,
                area.y + 38,
                "Everything here works offline. Pick a topic:",
                COLOR_TEXT_MUTED,
                false,
            );
            for (i, (title, _)) in HELP_PAGES.iter().enumerate() {
                let rect = help_row_rect(area, i);
                tile(target, rect, hover(rect), 0xFF261B36);
                text(target, rect.x + 10, rect.y + 7, title, COLOR_TEXT_PRIMARY, false);
                text(target, rect.x + rect.w as i32 - 24, rect.y + 7, ">", COLOR_TEXT_MUTED, false);
            }
        }
        Some(page) => {
            let Some((title, lines)) = HELP_PAGES.get(page as usize) else {
                return;
            };
            text(target, area.x + 16, area.y + 14, title, COLOR_TEXT_PRIMARY, true);
            let mut y = area.y + HELP_ROW_TOP;
            for line in *lines {
                text(target, area.x + 16, y, line, COLOR_TEXT_PRIMARY, false);
                y += 21;
            }
            let back = help_back_rect(area);
            tile(target, back, hover(back), 0xFF261B36);
            text(target, back.x + 10, back.y + 7, "< Back", COLOR_TEXT_PRIMARY, false);
            let _ = clipped_text;
        }
    }
}
