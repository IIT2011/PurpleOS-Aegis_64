//! Single source of truth for per-application presentation metadata.
//!
//! The compositor used to scatter knowledge about specific application ids
//! across the window manager, the dock and the desktop shell. Everything now
//! goes through this catalog: an app's label, icon, accent, client-side
//! decoration behaviour and title-strip policy live in one table.
//!
//! The long-term home for this metadata is the signed application bundle; its
//! metadata section has no published schema yet, so this catalog is the single
//! kernel-side source until that format exists.

use super::desktop::COLOR_NEON_VIOLET;
use super::icons::TablerAppIcon;

#[derive(Clone, Copy)]
pub struct AppProfile {
    /// Human-readable name. Empty means "use the application id".
    pub label: &'static str,
    pub icon: TablerAppIcon,
    pub accent: u32,
    /// The client draws its own titlebar and window controls.
    pub csd: bool,
    /// A CSD client whose top strip is a drag area rather than app controls.
    pub title_strip: bool,
}

const DEFAULT_PROFILE: AppProfile = AppProfile {
    label: "",
    icon: TablerAppIcon::Code,
    accent: COLOR_NEON_VIOLET,
    csd: false,
    title_strip: false,
};

const APPS: [(&str, AppProfile); 6] = [
    (
        "terminal",
        AppProfile {
            label: "Purple Terminal",
            icon: TablerAppIcon::Terminal,
            accent: 0xFF63DFC9,
            csd: true,
            title_strip: true,
        },
    ),
    (
        "purple.files",
        AppProfile {
            label: "Purple Files",
            icon: TablerAppIcon::Files,
            accent: 0xFFFFC078,
            csd: true,
            title_strip: true,
        },
    ),
    (
        "purple.settings",
        AppProfile {
            label: "Purple Settings",
            icon: TablerAppIcon::Settings,
            accent: COLOR_NEON_VIOLET,
            csd: true,
            title_strip: true,
        },
    ),
    (
        "purple.monitor",
        AppProfile {
            label: "System Monitor",
            icon: TablerAppIcon::Monitor,
            accent: 0xFF38BDF8,
            csd: true,
            title_strip: true,
        },
    ),
    (
        "purple.edit",
        AppProfile {
            label: "Purple Edit",
            icon: TablerAppIcon::Code,
            accent: 0xFFA855F7,
            csd: true,
            title_strip: true,
        },
    ),
    (
        "purple.gecko",
        AppProfile {
            label: "Purple Gecko",
            icon: TablerAppIcon::Code,
            accent: 0xFFB87BFF,
            csd: false,
            title_strip: false,
        },
    ),
];

pub fn profile(id: &str) -> AppProfile {
    APPS.iter()
        .find(|(app_id, _)| *app_id == id)
        .map_or(DEFAULT_PROFILE, |(_, profile)| *profile)
}

/// Display label for `id`, falling back to the id itself.
pub fn label(id: &str) -> &str {
    let label = profile(id).label;
    if label.is_empty() {
        id
    } else {
        label
    }
}

/// Whether the app draws its own titlebar and controls.
pub fn is_csd(id: &str) -> bool {
    profile(id).csd
}

/// Whether the CSD app's top strip is a window drag area.
pub fn title_strip(id: &str) -> bool {
    profile(id).title_strip
}
