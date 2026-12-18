//! Outbound webhook delivery: egress guard, Standard Webhooks signing and the worker.

#[allow(dead_code)] // `for_tests_allow_loopback` is only used by tests
pub mod guard;
pub mod sign;
pub mod worker;
