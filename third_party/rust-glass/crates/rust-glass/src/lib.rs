//! UI framework core that runs both on the host (with a winit/wgpu backend)
//! and inside a `no_std` kernel (with an OS-provided surface renderer).
//!
//! The immediate-mode interface in [`Context`], [`Ui`], the widgets, the
//! paint list and the input model are platform neutral. Host-only pieces
//! ([`app`], [`headless`], the wgpu renderer and the cosmic-text engine) are
//! compiled behind the default `std` feature. A kernel build enables the
//! `kernel` feature instead and supplies its own text rasterizer and
//! renderer; `rust-glass-purple` is the Purple OS / Aegis64 adapter.

#![cfg_attr(not(feature = "std"), no_std)]
#![warn(missing_docs)]

#[macro_use]
extern crate alloc;

pub mod accessibility;
pub mod animation;
#[cfg(feature = "std")]
pub mod app;
pub mod color;
pub mod context;
pub mod geometry;
#[cfg(feature = "std")]
pub(crate) mod gpu;
#[cfg(feature = "std")]
pub mod headless;
pub mod icon;
#[cfg(not(feature = "std"))]
mod icon_kernel;
pub mod input;
pub mod material;
pub mod paint;
pub mod quality;
pub mod soft;
#[cfg(feature = "std")]
pub mod text;
#[cfg(not(feature = "std"))]
#[path = "text_kernel.rs"]
pub mod text;
pub mod theme;
pub mod ui;
pub mod widgets;

/// How to build an app with rust-glass, with examples for every part of the
/// API.
#[doc = include_str!("../GUIDE.md")]
pub mod guide {}

#[cfg(feature = "std")]
pub use app::{App, FrameInfo, FrameStats, FrameTimes, Options, WindowIcon, run};
pub use color::Color;
pub use context::{Context, Id, Order, Response, Sense, Waker};
pub use geometry::{Rect, Vec2, rect, vec2};
pub use icon::Icon;
pub use material::{Corner, Glass, GlassShape, Material};
pub use paint::{ImageId, Painter};
pub use quality::Quality;
pub use soft::{SoftRenderer, SoftTarget, render_frame};
pub use theme::{Surface, Theme};
pub use ui::{Ui, Widget};
/// The windowing library rust-glass runs on, for [`App::window_created`].
#[cfg(feature = "std")]
pub use winit;

/// Everything an app usually needs: `use rust_glass::prelude::*;`
pub mod prelude {
    pub use crate::animation::{Spring, Tuning};
    pub use crate::text::{TextAlign, TextStyle, Weight};
    pub use crate::ui::Align;
    pub use crate::widgets::button::{Button, ButtonGroup, ButtonKind, ButtonSize, SplitButton};
    pub use crate::widgets::checkbox::{Checkbox, Radio};
    pub use crate::widgets::collapsing::Collapsing;
    pub use crate::widgets::color_picker::ColorPicker;
    pub use crate::widgets::dialog::{alert, modal, sheet};
    pub use crate::widgets::image::Image;
    pub use crate::widgets::list::{SettingsRow, nav_list, section, table};
    pub use crate::widgets::menu::{ComboBox, MenuButton, MenuItem, context_menu};
    pub use crate::widgets::panel::{Panel, region};
    pub use crate::widgets::popup::{popup, tooltip};
    pub use crate::widgets::progress::{Gauge, ProgressBar, Spinner};
    pub use crate::widgets::scroll::ScrollArea;
    pub use crate::widgets::segmented::Segmented;
    pub use crate::widgets::slider::{DragValue, Slider, Stepper};
    pub use crate::widgets::tab_bar::TabBar;
    pub use crate::widgets::text_edit::TextEdit;
    pub use crate::widgets::toggle::Toggle;
    pub use crate::widgets::window::Window;
    #[cfg(feature = "std")]
    pub use crate::{App, FrameInfo, FrameStats, FrameTimes, Options, WindowIcon, run};
    pub use crate::{
        Color, Context, Corner, Glass, GlassShape, Icon, Id, ImageId, Material, Order, Quality, Rect,
        Response, Sense, Surface, Theme, Ui, Vec2, Widget, rect, vec2,
    };
}
