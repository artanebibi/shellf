//! Numbers for the performance targets (spec "Performance targets"): when the process
//! started, its memory use and its GPU memory use, so the app can show and log them.

use std::time::SystemTime;

use crate::error::WinError;

/// When this process was created (`GetProcessTimes`), for measuring cold start.
pub fn process_start_time() -> Result<SystemTime, WinError> {
    unimplemented!("win worker")
}

/// Memory used by this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryUsage {
    /// Physical memory in use (Task Manager "Memory (active private working set)" is close).
    pub working_set_bytes: u64,
    /// Private memory committed by the process.
    pub private_bytes: u64,
}

/// Memory use of this process (`GetProcessMemoryInfo`).
pub fn process_memory() -> Result<MemoryUsage, WinError> {
    unimplemented!("win worker")
}

/// GPU memory used by this process, summed over hardware adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuMemoryUsage {
    /// Task Manager's "Dedicated GPU memory" (DXGI local segment group).
    pub dedicated_bytes: u64,
    /// Task Manager's "Shared GPU memory" (DXGI non-local segment group).
    pub shared_bytes: u64,
}

/// GPU memory use of this process (`IDXGIAdapter3::QueryVideoMemoryInfo`).
pub fn gpu_memory() -> Result<GpuMemoryUsage, WinError> {
    unimplemented!("win worker")
}
