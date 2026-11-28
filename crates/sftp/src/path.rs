//! Remote paths are POSIX paths (`/` separated), whatever the local OS is.

/// `dir` joined with one `name`.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The folder above `path`; `/` stays `/`.
pub fn parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => trimmed[..i].to_owned(),
    }
}

/// The last part of `path`.
pub fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// Checks a new file or folder name typed by the user: one plain sentence if it cannot be
/// used.
pub fn check_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Type a name.");
    }
    if name == "." || name == ".." {
        return Err("This name cannot be used.");
    }
    if name.contains('/') || name.contains('\0') {
        return Err("A name cannot contain / .");
    }
    Ok(name)
}

/// A local file name from a remote one, safe for Windows: reserved characters become `_`.
pub fn local_name(remote_name: &str) -> String {
    let cleaned: String = remote_name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).to_owned();
    if cleaned.is_empty() {
        "download".to_owned()
    } else {
        cleaned
    }
}

/// Resolves a folder the shell reported: `~` and `~/x` against `home`; absolute paths stay.
/// `None` for anything else (a relative path cannot be placed).
pub fn resolve_reported(reported: &str, home: &str) -> Option<String> {
    if reported == "~" {
        return Some(home.to_owned());
    }
    if let Some(rest) = reported.strip_prefix("~/") {
        return Some(join(home, rest));
    }
    reported.starts_with('/').then(|| reported.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_parents() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/home/a", "b"), "/home/a/b");
        assert_eq!(parent("/home/a/b"), "/home/a");
        assert_eq!(parent("/home/"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(file_name("/home/a/b.txt"), "b.txt");
        assert_eq!(file_name("/home/a/"), "a");
    }

    #[test]
    fn names() {
        assert_eq!(check_name(" new "), Ok("new"));
        assert!(check_name("").is_err());
        assert!(check_name("..").is_err());
        assert!(check_name("a/b").is_err());
        assert_eq!(local_name("a:b?.txt"), "a_b_.txt");
        assert_eq!(local_name("con. "), "con");
        assert_eq!(local_name("..."), "download");
    }

    #[test]
    fn reported_folders() {
        assert_eq!(resolve_reported("~", "/home/u").as_deref(), Some("/home/u"));
        assert_eq!(
            resolve_reported("~/src", "/home/u").as_deref(),
            Some("/home/u/src")
        );
        assert_eq!(resolve_reported("/etc", "/home/u").as_deref(), Some("/etc"));
        assert_eq!(resolve_reported("src", "/home/u"), None);
    }
}
