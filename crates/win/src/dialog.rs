//! A plain Windows message box, for errors before the GPUI window exists (for example
//! "shellf is already running").

/// Shows a modal error message box (`MessageBoxW`) and waits for OK.
pub fn show_error(title: &str, message: &str) {
    let _ = (title, message);
    unimplemented!("win worker")
}
