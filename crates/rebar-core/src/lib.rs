//! the logic of rebar: config, scan, lockfile, plan, Open Cloud and codegen.
pub mod cloud;
pub mod codegen;
pub mod config;
pub mod error;
pub mod lock;
pub mod plan;
pub mod process;
pub mod scan;
pub mod sync;

pub use error::Error;
