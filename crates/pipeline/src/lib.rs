//! Privacy Avatar core pipeline.
//!
//! Everything in this crate runs on the user's machine and makes no network
//! calls. It turns a letter into pseudonymised, numbered sentences and keeps
//! the placeholder -> real value map private to [`Session`].

pub mod detect;
pub mod extract;
pub mod sentences;
mod session;

pub use detect::{detect, Entity, Label, Source};
pub use session::{Leak, Restored, Session};
