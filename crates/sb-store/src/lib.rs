//! SQLite catalog, raw file store, secrets, settings and the `sqlite-fts`
//! search backend.

pub mod accounts;
pub mod budget;
pub mod catalog;
pub mod entries;
pub mod error;
pub mod fts;
pub mod home;
pub mod import;
pub mod items;
pub mod links;
pub mod lock;
pub mod perms;
pub mod publications;
pub mod rawstore;
pub mod runs;
pub mod secrets;
pub mod settings;
pub mod stats;
pub mod sync;

pub use accounts::Account;
pub use budget::{ModelSpend, NewUsage, PeriodRow, Spend, UsageOutcome};
pub use catalog::{Catalog, SCHEMA_VERSION};
pub use entries::{
    Entry, EntryFilter, EntryUpdate, NormalizedUpdate, RawObjectRow, Section, StoredRaw,
    SummaryCommit, SummaryDecision, SummaryRecord, UpsertResult,
};
pub use error::{Result, StoreError};
pub use home::Home;
pub use items::{ItemFilter, ItemRow, ItemsCoverage, RecentFilter};
pub use links::{LinkOutcome, LinkRow, link_backoff, record_link_outcome_tx};
pub use lock::SyncLock;
pub use publications::{Claim, Publication, PublicationStatus};
pub use runs::{Issue, Run};
pub use secrets::SecretScope;
pub use sync::{CommitBatch, QueueRow};
