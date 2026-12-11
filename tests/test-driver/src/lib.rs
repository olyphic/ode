//! Bounded subprocess execution and non-vacuous integration-test orchestration.
//! Child diagnostics never become driver diagnostics or artifacts.
pub mod infra;
pub mod linux_credentials;
pub mod package;
pub mod process;
pub mod terminal;
pub mod tuwunel;
pub mod vendor;
pub mod vendor_opentui;
pub mod vendor_sdk;
pub mod vendor_stack;

pub mod vendor_tool;
