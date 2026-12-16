mod client;
pub mod secrets;

pub(crate) use client::validate_slug;
pub use client::*;
