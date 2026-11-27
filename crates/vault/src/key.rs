//! Memory for the 256-bit data key and other key material.
//!
//! On Windows the bytes live in a page pinned with `VirtualLock` (from `shellf-win`), so
//! they are never written to the page file, and are wiped before the page is freed. On other
//! systems (only used to run the tests on a Linux dev box) a zeroizing heap box is used.
