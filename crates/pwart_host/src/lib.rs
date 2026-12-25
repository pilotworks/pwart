//! What every program that uses pwart has to do itself: get an image to draw into from a
//! window, and find fonts. Shared by the programs in this workspace, not published.

mod fonts;
pub mod surface;

pub use fonts::{FontFamily, FontStyle, SystemFonts};
