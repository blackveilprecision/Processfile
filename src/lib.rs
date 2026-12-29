//! Processfile: Development Process as Code.
//!
//! `engine`, `model` and `policy` make every decision and perform no I/O. `config` turns the files of a trusted revision
//! into a process definition, `artifact` describes stored results, `provenance` explains decisions, and `store` keeps
//! all of it. `executor` carries out what the engine asks for: in a `workspace`, with agents and checks that a `supervisor`
//! runs within a `boundary`, and at the end with a `merge`. `accounts`
//! picks the Claude Code login of a turn, if the machine has several. `briefing` tells an agent what to do, `runtime` and `cli` start
//! it, `form` is what it answers in, and `evidence` follows the references that it names. `git` is the way to all
//! repositories. `fault` lets tests end the program at any of these steps. `docs/architecture.md` describes the behavior,
//! and §N in comments refers to its sections.

pub mod accounts;
pub mod artifact;
pub mod boundary;
pub mod briefing;
pub mod cli;
pub mod config;
pub mod diagnostics;
#[cfg(feature = "faults")]
pub mod disposable;
pub mod engine;
pub mod evidence;
pub mod executor;
pub mod fault;
pub mod form;
pub mod git;
pub mod merge;
pub mod model;
pub mod policy;
mod preflight;
pub mod provenance;
pub mod resolution;
pub mod runtime;
pub mod settings;
pub mod store;
pub mod supervisor;
pub mod workspace;
