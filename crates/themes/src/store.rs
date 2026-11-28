//! The user's own themes: one `.toml` file each in the data folder's `themes` folder.
//! Themes hold no machine data, so these are plain files (hard rule 5 allows it).
//! Every function here does disk I/O: call them on a background thread.

use std::io;
use std::path::{Path, PathBuf};

use crate::Theme;
use crate::format::MAX_FILE_BYTES;

/// Names Windows reserves for devices; a file may not be called that.
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// A file name (without extension) for a theme name: letters, digits, spaces, `-`, `_`,
/// `(` and `)` are kept, anything else becomes `_`; never empty, never a reserved name.
pub fn file_stem(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .take(crate::MAX_NAME_CHARS)
        .collect();
    stem = stem.trim().trim_end_matches('.').to_string();
    if stem.is_empty() {
        stem = "theme".into();
    }
    if RESERVED.contains(&stem.to_lowercase().as_str()) {
        stem.push('_');
    }
    stem
}

/// The result of reading the themes folder.
#[derive(Debug, Default)]
pub struct Loaded {
    pub themes: Vec<Theme>,
    /// File names (not paths, not contents) that could not be read as themes.
    pub broken: Vec<String>,
}

/// The themes folder.
#[derive(Clone, Debug)]
pub struct ThemeStore {
    dir: PathBuf,
}

impl ThemeStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reads every `*.toml` theme. A broken file is skipped and only its file name logged.
    /// A missing folder means no user themes.
    pub fn load_all(&self) -> Loaded {
        let mut loaded = Loaded::default();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return loaded;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
            })
            .collect();
        paths.sort();
        for path in paths {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            match read_theme(&path) {
                Some(theme) => loaded.themes.push(theme),
                None => {
                    log::warn!("theme file {file_name} could not be read; skipped");
                    loaded.broken.push(file_name);
                }
            }
        }
        loaded
    }

    /// The file a theme with this name is kept in.
    pub fn path_for(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{}.toml", file_stem(name)))
    }

    /// Writes the theme (replacing its earlier file), through a temporary file so a crash
    /// never leaves half a theme. If a different theme already uses the file name (two
    /// names that clean up the same), a number is added to the file name.
    pub fn save(&self, theme: &Theme) -> io::Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.free_path(theme);
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, theme.to_toml())?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    fn free_path(&self, theme: &Theme) -> PathBuf {
        let stem = file_stem(&theme.name);
        for n in 1.. {
            let path = if n == 1 {
                self.dir.join(format!("{stem}.toml"))
            } else {
                self.dir.join(format!("{stem} {n}.toml"))
            };
            match read_theme(&path) {
                Some(other) if !other.name.eq_ignore_ascii_case(&theme.name) => continue,
                _ => return path,
            }
        }
        unreachable!("the loop above always returns")
    }

    /// Deletes the file holding the theme with this name. True if one was deleted.
    pub fn delete(&self, name: &str) -> io::Result<bool> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Ok(false);
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
                && read_theme(&path).is_some_and(|t| t.name.eq_ignore_ascii_case(name))
            {
                std::fs::remove_file(&path)?;
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn read_theme(path: &Path) -> Option<Theme> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Theme::from_toml(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Theme {
        let mut t = Theme::campbell();
        t.name = name.into();
        t
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_stem("Nord (2)"), "Nord (2)");
        assert_eq!(file_stem("a/b\\c:d*e?"), "a_b_c_d_e_");
        assert_eq!(file_stem("..."), "___");
        assert_eq!(file_stem(""), "theme");
        assert_eq!(file_stem("CON"), "CON_");
        assert_eq!(file_stem("..."), "___");
        assert_eq!(file_stem(""), "theme");
    }

    #[test]
    fn save_load_delete() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ThemeStore::new(dir.path().join("themes"));
        assert!(store.load_all().themes.is_empty());
        store.save(&named("Mine")).expect("save");
        store.save(&named("a/b")).expect("save");
        // "a_b" cleans up to the same file name as "a/b": it gets its own file.
        let second = store.save(&named("a_b")).expect("save");
        assert!(second.ends_with("a_b 2.toml"));
        // Saving "Mine" again replaces its file.
        let mut changed = named("Mine");
        changed.foreground = shellf_core::RgbColor::from_u32(0x123456);
        store.save(&changed).expect("save");
        std::fs::write(store.dir().join("broken.toml"), "not = [a theme").expect("write");
        std::fs::write(store.dir().join("notes.txt"), "ignored").expect("write");
        let loaded = store.load_all();
        assert_eq!(loaded.broken, vec!["broken.toml".to_string()]);
        let mut names: Vec<_> = loaded.themes.iter().map(|t| t.name.clone()).collect();
        names.sort();
        assert_eq!(names, ["Mine", "a/b", "a_b"]);
        let mine = loaded
            .themes
            .iter()
            .find(|t| t.name == "Mine")
            .expect("mine");
        assert_eq!(mine.foreground, changed.foreground);
        assert!(store.delete("MINE").expect("delete"));
        assert!(!store.delete("Mine").expect("delete"));
        assert_eq!(store.load_all().themes.len(), 2);
    }
}
