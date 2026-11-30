//! Shared by the tests that need a real sshd.
#![allow(dead_code)]

#[cfg(unix)]
pub mod sshd;
