//! M09 Spotlight FFI exports (ABI 2.2 coarse UTF-8/POD API + frozen ABI 2.1 shims).

mod ai_abi;
mod chat_abi;
mod engine_abi;
#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod pods;

pub use ai_abi::*;
pub use chat_abi::*;
pub use engine_abi::*;
#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use pods::*;

#[cfg(test)]
mod tests;
