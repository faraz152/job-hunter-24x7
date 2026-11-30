//! Core domain model and plugin traits for jobhunt.
//!
//! Everything else in the workspace depends on this crate and nothing here
//! depends on a specific source, provider or storage backend.
//!
//! * [`Job`] — a normalized job posting, regardless of where it came from.
//! * [`RawPost`] — unstructured text from a social platform that *might* be a job.
//! * [`Connector`] — the trait every source (HN, Greenhouse, Reddit, …) implements.

mod connector;
mod job;
mod query;
pub mod text;

pub use connector::{Connector, ConnectorError, FetchContext, Fetched, SourceInfo, SourceKind};
pub use job::{ExtractionMethod, Job, RawPost, RemoteKind, Salary, SalaryPeriod};
pub use query::Query;
