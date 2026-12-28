//! AutoEq's list of measurements: reading it, searching it and downloading
//! from it. No drawing code, and nothing here goes online by itself.
//!
//! Data: <https://github.com/jaakkopasanen/AutoEq> (MIT).
#![forbid(unsafe_code)]

mod client;
mod index;
mod search;

pub use client::{Client, Error, Fetched};
pub use index::{Form, Index, Measurement, Model, parse};
pub use search::Query;
