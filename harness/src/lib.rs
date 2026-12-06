//! Assay judges an alternative Rust compiler, the candidate, against the
//! official one, the reference: given the same input, does the candidate
//! reach the same verdict?
//!
//! A verdict is one of rejected, accepted, or ran with this exit status and
//! this stdout. Nothing a compiler prints is ever compared.

pub mod archive;
pub mod baseline;
pub mod basic;
pub mod bench;
pub mod cache;
pub mod cargo;
pub mod cli;
pub mod compiler;
pub mod config;
pub mod corpus;
pub mod crates;
pub mod directives;
pub mod doctor;
pub mod fuzz;
pub mod http;
pub mod outcome;
pub mod patch;
pub mod process;
pub mod recipe;
pub mod report;
pub mod run;
pub mod sandbox;
pub mod schedule;
pub mod scratch;
pub mod select;
pub mod suite;
