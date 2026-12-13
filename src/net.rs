//! Shared HTTP clients.
//!
//! ureq's `timeout()` is a deadline for the whole request including the body,
//! so a 60 s limit aborts any large mod or installer on a slow connection.
//! File transfers therefore only bound the connect phase and each individual
//! read; a stalled connection still fails, a slow one keeps going.
//!
//! Every agent carries [`crate::shield::ShieldMiddleware`], which gets requests to zakoland.pl
//! through the psShield check.

use crate::version::VERSION;
use std::time::Duration;

pub fn user_agent() -> String {
    format!("ZakolandLauncher/{VERSION}")
}

/// Client for downloads of unknown duration.
pub fn download_agent() -> ureq::Agent {
    builder()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(45))
        .timeout_write(Duration::from_secs(45))
        .build()
}

/// Client for small JSON calls that should fail fast.
pub fn api_agent(total_secs: u64) -> ureq::Agent {
    api_agent_with_connect(10, total_secs)
}

pub fn api_agent_with_connect(connect_secs: u64, total_secs: u64) -> ureq::Agent {
    builder()
        .timeout_connect(Duration::from_secs(connect_secs))
        .timeout(Duration::from_secs(total_secs))
        .build()
}

fn builder() -> ureq::AgentBuilder {
    ureq::AgentBuilder::new()
        .user_agent(&user_agent())
        .middleware(crate::shield::ShieldMiddleware)
}
