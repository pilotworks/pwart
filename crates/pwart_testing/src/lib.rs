//! Scenes and image comparison, shared by tests and the viewer. Not published.
#![forbid(unsafe_code)]

mod checking_backend;
mod compare;
pub mod fonts;
pub mod page;
mod png_file;
mod random;
mod reference;
pub mod scenes;

pub use checking_backend::CheckingBackend;
pub use compare::{Difference, Tolerance, assert_images_match, difference, save_images};
pub use png_file::{read_png, write_png};
pub use random::{
    Random, changed_picture, picture_with_rect, random_path, random_picture, strange_picture,
};
pub use reference::{ReferenceState, check_reference, reference_path, update_reference};
