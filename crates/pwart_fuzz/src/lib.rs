//! Looks for input that makes pwart panic, hang or run out of memory.
//!
//! Random input rarely gets far: nearly all of it is rejected early. This fuzzer
//! changes input that already worked a little at a time, and keeps every variant that
//! reached new code. `main.rs` explains how to run it.

pub mod bytes;
pub mod coverage;
pub mod engine;
pub mod memory;
pub mod targets;
