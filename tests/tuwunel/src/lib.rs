//! Test adapter for the production store opener. This crate never uses OS credentials or profiles.
//!
//! Only the three fields read by secure_store::open are supplied here. The opener itself is the
//! application's source, including the encrypted-only SDK guard and the separate cache stores.
//! Run the integration target explicitly; the application's own store unit tests live in ode.
pub mod config {
    use std::path::PathBuf;

    use matrix_sdk::ruma::OwnedUserId;

    pub struct ApplicationSettings {
        pub user_id: OwnedUserId,
        pub sqlite_dir: PathBuf,
        pub sqlite_cache_dir: PathBuf,
    }
}

#[cfg(not(test))]
#[path = "../../../src/secure_store.rs"]
pub mod secure_store;
