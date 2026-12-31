//! Where a downloaded file lands. The name comes from whoever sent the file, or from the server, so it never decides that.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Room for " (12)" and the ending within what file systems take (255 bytes).
const LONGEST: usize = 200;

/// The name as one plain file name: no folders, no drives, nothing that makes it look like another name.
pub fn plain(raw: &str) -> String {
    let s: String = raw.chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}' | '\u{061C}' | '\u{FEFF}'))
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    // Windows drops dots and spaces at the end; one at the start hides the file elsewhere.
    let s = s.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let (stem, ending) = split(s);
    let mut stem = stem.to_string();
    while stem.len() + ending.len() > LONGEST && stem.pop().is_some() {}
    // To Windows these are devices, with any ending.
    let first = stem.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |p: &str| first.strip_prefix(p).is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    if stem.is_empty() || matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT") {
        stem.insert_str(0, "file");
    }
    stem + ending
}

/// "notes.txt" into "notes" and ".txt". What is too long for an ending belongs to the name.
fn split(s: &str) -> (&str, &str) {
    match s.rfind('.') { Some(i) if i > 0 && s.len() - i <= 16 => s.split_at(i), _ => (s, "") }
}

/// Saves into `folder` and says where. A file that is there already stays: the new one is called "name (2)".
fn save_in(folder: &Path, raw: &str, data: &[u8]) -> Result<PathBuf, String> {
    let name = plain(raw);
    let (stem, ending) = split(&name);
    for n in 1..1000 {
        let path = folder.join(if n == 1 { name.clone() } else { format!("{stem} ({n}){ending}") });
        // Only a new file: not over one of yours, and not through a link that lies there.
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(data) { drop(f); let _ = std::fs::remove_file(&path); return Err(format!("the file could not be saved: {e}")); }
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || path.exists() => continue,
            Err(e) => return Err(format!("the file could not be saved: {e}")),
        }
    }
    Err("there are too many files with this name in the downloads folder".into())
}

/// Saves a download into this computer's downloads folder and says where. An app on a phone may not write there: the page hands the file over
/// to the phone (`toDownloads` in client/src/lib/phoneFiles.ts), from a folder of its own.
pub fn save(raw: &str, data: &[u8]) -> Result<PathBuf, String> {
    if cfg!(target_os = "android") {
        let own = std::env::temp_dir().join("saved");
        std::fs::create_dir_all(&own).map_err(|e| format!("the file could not be saved: {e}"))?;
        return save_in(&own, raw, data);
    }
    save_in(&dirs::download_dir().or_else(dirs::home_dir).ok_or("this computer has no downloads folder")?, raw, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_never_leaves_the_folder() {
        let top = tempfile::tempdir().unwrap();
        let folder = top.path().join("Downloads");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(top.path().join("mine.txt"), "mine").unwrap();
        for raw in ["../mine.txt", "..\\mine.txt", "a/../../mine.txt", &top.path().join("mine.txt").to_string_lossy(), "C:\\Windows\\x.dll", "D:x", "a.txt:stream", "", ".", "..", "/", "\u{202e}", "...hidden", "CON", "nul.txt", "Com1.tar.gz", &"é".repeat(400), &format!("{}.png", "x".repeat(400))] {
            let p = save_in(&folder, raw, b"theirs").unwrap_or_else(|e| panic!("{raw:?}: {e}"));
            assert_eq!(p.parent(), Some(folder.as_path()), "{raw:?}");
            assert_eq!(p.canonicalize().unwrap().parent(), Some(folder.canonicalize().unwrap().as_path()), "{raw:?}");
            assert_eq!(std::fs::read(&p).unwrap(), b"theirs");
        }
        assert_eq!(std::fs::read(top.path().join("mine.txt")).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(top.path()).unwrap().count(), 2);
    }

    #[test]
    fn ordinary_names_stay_as_they_are() {
        for n in ["Report 2026 (final).pdf", "archive.tar.gz", "Übung – 1.txt", "写真.zip", "Makefile", "computer.txt", "console.log", "v1.2 notes"] { assert_eq!(plain(n), n); }
        assert_eq!(plain("invoice\u{202e}gnp.exe"), "invoicegnp.exe");
        assert_eq!(plain("nul.txt"), "filenul.txt");
    }

    #[test]
    fn a_file_that_is_there_stays() {
        let d = tempfile::tempdir().unwrap();
        let names: Vec<_> = (0..3).map(|i| save_in(d.path(), "a.txt", &[i]).unwrap().file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["a.txt", "a (2).txt", "a (3).txt"]);
        assert_eq!(std::fs::read(d.path().join("a.txt")).unwrap(), [0]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_lies_there_is_not_followed() {
        let d = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(out.path().join("x"), d.path().join("a.txt")).unwrap();
        assert_eq!(save_in(d.path(), "a.txt", b"1").unwrap(), d.path().join("a (2).txt"));
        assert!(!out.path().join("x").exists());
    }
}
