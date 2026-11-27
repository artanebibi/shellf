//! The error type for Windows API failures.

/// A Windows API call failed. `context` names the call in plain words.
#[derive(Debug, thiserror::Error)]
#[error("{context}: {source}")]
pub struct WinError {
    /// What we were trying to do, for example "lock memory pages".
    pub context: &'static str,
    /// The underlying Windows error (HRESULT and message).
    #[source]
    pub source: windows::core::Error,
}
