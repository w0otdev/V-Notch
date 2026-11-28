//! Frozen ABI 2.1 legacy compatibility shims for M04 (`legacy-shims` feature).

pub mod policies;
pub mod win32;

pub use policies::*;
pub use win32::*;
