//! Processfile: Development Process as Code.
//!
//! `engine`, `model` and `policy` make every decision and perform no I/O. `config` turns the files of a trusted revision
//! into a process definition, `artifact` describes stored results, `provenance` explains decisions, and `store` keeps
//! all of it. `docs/architecture.md` describes the behavior, and §N in comments refers to its sections.

pub mod artifact;
pub mod config;
pub mod engine;
pub mod model;
pub mod policy;
pub mod provenance;
pub mod store;
