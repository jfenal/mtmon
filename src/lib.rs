//! mtmon library target.
//!
//! Exists so the `/proc` parsers and the rate computations can be exercised
//! as integration tests from `tests/` with checked-in fixtures, rather than
//! only from unit tests that can read the live `/proc`.

pub mod capture;
pub mod metrics;
pub mod ui;
