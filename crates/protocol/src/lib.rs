//! Protocol types shared by the server and Rust clients.

pub mod error;
pub mod http;
mod value;

pub use value::{Id, Text, Timestamp};
