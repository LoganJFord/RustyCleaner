//! Finds installed Windows programs and the traces they leave behind.
//! Nothing in this crate changes the computer: files are only read, and
//! registry keys are only opened with read access.

pub mod matching;
#[cfg(windows)]
pub mod win;
pub mod look;
pub mod model;
pub mod registry;
pub mod icons;

#[cfg(windows)]
pub mod apps;
#[cfg(windows)]
pub mod scan;
#[cfg(windows)]
pub mod clean;
#[cfg(windows)]
pub mod ui;
