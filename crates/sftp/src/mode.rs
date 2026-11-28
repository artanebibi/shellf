//! Unix permission bits: shown as `rwxr-xr-x`, typed as octal like `755`.

/// The nine permission letters of `mode` (setuid, setgid and sticky shown like `ls`).
pub fn format(mode: u32) -> String {
    let bit = |mask: u32, c: char| if mode & mask != 0 { c } else { '-' };
    let mut out: Vec<char> = vec![
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        bit(0o100, 'x'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        bit(0o010, 'x'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        bit(0o001, 'x'),
    ];
    let special = |out: &mut Vec<char>, index: usize, flag: u32, set: char, unset: char| {
        if mode & flag != 0 {
            out[index] = if out[index] == 'x' { set } else { unset };
        }
    };
    special(&mut out, 2, 0o4000, 's', 'S');
    special(&mut out, 5, 0o2000, 's', 'S');
    special(&mut out, 8, 0o1000, 't', 'T');
    out.into_iter().collect()
}

/// Octal permissions typed by the user (`644`, `0755`, `1777`); `None` if not valid.
pub fn parse_octal(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || text.len() > 4 || !text.chars().all(|c| ('0'..='7').contains(&c)) {
        return None;
    }
    u32::from_str_radix(text, 8).ok()
}

/// `mode` as four octal digits without the file type bits.
pub fn octal(mode: u32) -> String {
    format!("{:04o}", mode & 0o7777)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_ls() {
        assert_eq!(format(0o755), "rwxr-xr-x");
        assert_eq!(format(0o100644), "rw-r--r--");
        assert_eq!(format(0o4755), "rwsr-xr-x");
        assert_eq!(format(0o1777), "rwxrwxrwt");
        assert_eq!(format(0o2640), "rw-r-S---");
    }

    #[test]
    fn parses_octal() {
        assert_eq!(parse_octal("644"), Some(0o644));
        assert_eq!(parse_octal(" 0755 "), Some(0o755));
        assert_eq!(parse_octal("1777"), Some(0o1777));
        assert_eq!(parse_octal("8"), None);
        assert_eq!(parse_octal("rwx"), None);
        assert_eq!(parse_octal("77777"), None);
        assert_eq!(octal(0o100644), "0644");
    }
}
