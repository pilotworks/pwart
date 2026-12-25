//! Images of all scenes from an earlier version, to notice when something changes that
//! nobody meant to change. Comparing two renderers does not show that, if they share the
//! code that changed.

use std::{io, path::PathBuf};

use pwart_core::Pixmap;

use crate::{Tolerance, assert_images_match, difference, read_png, write_png};

/// Other platforms round sines and roots differently.
const TOLERANCE: Tolerance = Tolerance {
    channel: 1,
    outliers: 0,
};

pub fn reference_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("references/{name}.png"))
}

/// Panics when the image is not the same as its reference, or if there is none.
pub fn check_reference(name: &str, actual: &Pixmap) {
    let path = reference_path(name);
    let expected = read_png(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}. Create it with `cargo run -p pwart_raster --example update_references`",
            path.display()
        )
    });
    assert_images_match(&format!("reference-{name}"), &expected, actual, TOLERANCE);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceState {
    Unchanged,
    New,
    Changed,
}

/// Replaces a reference, but only if the image is noticeably different. Otherwise every
/// update would touch all files.
pub fn update_reference(name: &str, actual: &Pixmap) -> io::Result<ReferenceState> {
    let path = reference_path(name);
    let state = match read_png(&path) {
        Err(_) => ReferenceState::New,
        Ok(old) => {
            let is_same_size = (old.width(), old.height()) == (actual.width(), actual.height());
            if is_same_size && difference(&old, actual, TOLERANCE).outliers == 0 {
                return Ok(ReferenceState::Unchanged);
            }
            ReferenceState::Changed
        }
    };
    write_png(actual, &path).map_err(io::Error::other)?;
    Ok(state)
}
