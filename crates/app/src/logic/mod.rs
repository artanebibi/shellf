//! Pure helpers with no GPUI or Windows calls, so their unit tests run on any machine.
//!
//! The app itself only runs on Windows (hard rule 1); on other systems these modules are
//! compiled for the tests only, which is why unused-code warnings are silenced there.
#![cfg_attr(not(windows), allow(dead_code))]

pub mod ai_access;
pub mod command_line;
pub mod device_unlock;
pub mod file_kinds;
pub mod format;
pub mod gate;
pub mod highlight_editor;
pub mod home;
pub mod icons;
pub mod import_plan;
pub mod keymap;
pub mod known_hosts;
pub mod light_dark;
pub mod logfile;
pub mod macro_keys;
pub mod map;
pub mod monitor;
pub mod multiexec;
pub mod panes;
pub mod paste;
pub mod reconnect;
pub mod sequencer;
pub mod session_form;
pub mod slot;
pub mod status;
pub mod stress;
pub mod tabs;
pub mod term_geometry;
pub mod test_sessions;
pub mod text_buffer;
pub mod theme_editor;
pub mod theme_picker;
pub mod time;
pub mod tree;
pub mod tunnels;
pub mod window;
