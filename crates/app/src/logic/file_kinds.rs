//! What kind of icon a remote file gets in the SSH browser (decision 140), and the order of
//! the listing (folders first, then by name).

/// The icon kind of a listing row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Folder,
    /// A folder whose name starts with a dot: drawn dimmer.
    HiddenFolder,
    Link,
    Archive,
    Image,
    Code,
    Text,
    Plain,
}

/// The kind for a row named `name`.
pub fn classify(name: &str, is_dir: bool, is_link: bool) -> Kind {
    if is_dir {
        return if name.starts_with('.') {
            Kind::HiddenFolder
        } else {
            Kind::Folder
        };
    }
    if is_link {
        return Kind::Link;
    }
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    const ARCHIVES: [&str; 12] = [
        "zip", "gz", "tgz", "bz2", "xz", "zst", "7z", "rar", "tar", "deb", "rpm", "jar",
    ];
    const IMAGES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "ico"];
    const CODE: [&str; 20] = [
        "sh", "bash", "py", "rs", "go", "js", "ts", "c", "h", "cpp", "java", "rb", "php", "pl",
        "lua", "json", "yaml", "yml", "toml", "xml",
    ];
    const TEXT: [&str; 7] = ["txt", "md", "log", "conf", "cfg", "ini", "csv"];
    if ARCHIVES.contains(&ext) {
        Kind::Archive
    } else if IMAGES.contains(&ext) {
        Kind::Image
    } else if CODE.contains(&ext) {
        Kind::Code
    } else if TEXT.contains(&ext) {
        Kind::Text
    } else {
        Kind::Plain
    }
}

/// The entry shown on row `row` of a listing sorted folders first, by name (`dirs` folders,
/// `count` entries). With `descending` the names run Z to A and folders stay first.
pub fn display_index(row: usize, dirs: usize, count: usize, descending: bool) -> usize {
    if !descending || row >= count {
        row
    } else if row < dirs {
        dirs - 1 - row
    } else {
        dirs + (count - 1 - row)
    }
}

/// Remembers recently visited folders, newest first, without repeats (memory only).
#[derive(Default)]
pub struct Recent {
    dirs: Vec<String>,
}

impl Recent {
    const MAX: usize = 12;

    pub fn visit(&mut self, dir: &str) {
        self.dirs.retain(|d| d != dir);
        self.dirs.insert(0, dir.to_owned());
        self.dirs.truncate(Self::MAX);
    }

    pub fn list(&self) -> &[String] {
        &self.dirs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert_eq!(classify("go", true, false), Kind::Folder);
        assert_eq!(classify(".cache", true, false), Kind::HiddenFolder);
        assert_eq!(classify("awscliv2.zip", false, false), Kind::Archive);
        assert_eq!(classify("a.TAR.GZ", false, false), Kind::Archive);
        assert_eq!(classify("x.png", false, false), Kind::Image);
        assert_eq!(classify("run.sh", false, false), Kind::Code);
        assert_eq!(classify("notes.md", false, false), Kind::Text);
        assert_eq!(classify(".bashrc", false, false), Kind::Plain);
        assert_eq!(classify("kubectl", false, false), Kind::Plain);
        assert_eq!(classify("current", false, true), Kind::Link);
    }

    #[test]
    fn descending_keeps_folders_first() {
        // Folders d0 d1, files f0 f1 f2.
        let order: Vec<usize> = (0..5).map(|r| display_index(r, 2, 5, true)).collect();
        assert_eq!(order, vec![1, 0, 4, 3, 2]);
        assert_eq!(display_index(3, 2, 5, false), 3);
    }

    #[test]
    fn recent_folders() {
        let mut r = Recent::default();
        for d in ["/a", "/b", "/a"] {
            r.visit(d);
        }
        assert_eq!(r.list(), ["/a", "/b"]);
        for i in 0..20 {
            r.visit(&format!("/{i}"));
        }
        assert_eq!(r.list().len(), 12);
        assert_eq!(r.list()[0], "/19");
    }
}
