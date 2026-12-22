use std::alloc::System;

use stats_alloc::{INSTRUMENTED_SYSTEM, StatsAlloc};

#[global_allocator]
pub(crate) static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

mod common;
mod perf {
    mod diagnostics;
    mod protocol_events;
    mod pty;
    mod resize;
}
