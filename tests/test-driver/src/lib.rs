//! Bounded subprocess execution and non-vacuous integration-test orchestration.
//! Child diagnostics never become driver diagnostics or artifacts.
pub mod infra;
pub mod linux_credentials;
pub mod package;
pub mod process;
pub mod terminal;
pub mod tuwunel;
pub mod vendor;
