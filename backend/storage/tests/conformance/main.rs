//! Cross-backend conformance suite: each case runs against every `impl Storage`.
//!
//! Memory and SQLite always run. Postgres and the Redis cache need a server, so
//! their tests are `#[ignore]`d:
//!
//! ```sh
//! LOREALM_TEST_POSTGRES_URL=postgresql://user:password@localhost/postgres \
//! LOREALM_TEST_REDIS_URL=redis://localhost:6379 \
//! cargo test -p lorealm_storage --test conformance -- --include-ignored
//! ```
//!
//! The Postgres role must be allowed to create databases: every test gets its own.
//!
//! A new case is an `async fn(&dyn Storage)` listed in its module's
//! `conformance!` call. It starts on an empty, migrated store.

#[macro_use]
mod harness;
mod support;

mod accounts;
mod characters;
mod conversations;
mod library;
mod lorebooks;
mod plugins;
mod realms;
mod settings;
