//! piko-core — the Rust decision core injected into X alongside the Piko
//! extension. The Kotlin/Java side keeps every hook site and the UI; this core
//! owns the per-response verdicts and the country store, and answers the
//! per-entry question (`nVerdict`) the timeline parse asks.
//!
//! When the library is missing, or an entry has no verdict (a timeline
//! replayed from a cache), the Java side falls back to its own path, so the
//! app behaves exactly like the original build in every case.

pub mod api;
pub mod config;
pub mod countries;
pub mod country_db;
pub mod deleted;
pub mod engine;
pub mod links;
pub mod muted;
mod lru;
pub mod reader;
pub mod request;
pub mod rewrite;
pub mod search;
pub mod voice;
mod scanner;

#[cfg(target_os = "android")]
mod jni_api;

#[cfg(not(target_os = "android"))]
pub mod ffi;
