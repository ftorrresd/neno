//! The parts of `neno-server` other crates use as a library. Everything
//! else lives in the binary (`main.rs`).
//!
//! - [`saved`]: the reader (and file format) of a Session's saved screen,
//!   which neno's fuzz targets (`crates/neno-fuzz`) drive with damaged
//!   files. It must not refer to the binary's modules.

pub mod saved;
