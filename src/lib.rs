//! Processfile: Development Process as Code.
//!
//! Milestone 1a.1 contains only the pure workflow engine. It performs no I/O and knows nothing about Git, SQLite,
//! processes or agents; `docs/architecture.md` describes the behavior, and §N in comments refers to its sections.

pub mod engine;
pub mod model;
pub mod policy;
