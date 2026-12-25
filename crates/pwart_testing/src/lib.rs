//! Scenes and image comparison, shared by tests and the viewer. Not published.
#![forbid(unsafe_code)]

mod compare;
pub mod fonts;
pub mod page;
mod png_file;
mod random;
pub mod scenes;

pub use compare::{Difference, Tolerance, assert_images_match, difference};
pub use png_file::write_png;
pub use random::{
    Random, changed_picture, picture_with_rect, random_path, random_picture, strange_picture,
};
