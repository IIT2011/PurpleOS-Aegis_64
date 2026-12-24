//! rust-glass rendered desktop chrome.
//!
//! The top bar is the first system surface migrated to the toolkit: it is
//! purely visual (the compositor has no hit tests on it), so it can be
//! replaced without touching window management or input routing.
//!
//! The bar is rendered into the top `BAR_HEIGHT` rows of the compositor back
//! buffer through [`purple_glass::PurpleGlass`] and the rust-glass software
//! renderer. Each frame redraws the whole bar strip: it is 28 rows, and the
//! backdrop under its translucent glass can change with the windows below.

pub mod bar;
pub mod metrics;
pub mod card;
pub mod glass;
pub mod lock;
