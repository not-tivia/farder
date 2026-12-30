//! Files on a phone (docs/modules/phone.md). The page asks the phone's own file chooser, and gets what is in the file but no path. The rest of
//! Farder works with paths, so the chosen file is put down here first, in the app's own folder that no other app can read.

use std::path::Path;

fn keep_in(folder: &Path, name: &str, part: &[u8], more: bool) -> Result<String, String> {
    use std::io::Write;
    let io = |e: std::io::Error| format!("the file could not be read: {e}");
    let path = folder.join(crate::downloads::plain(name));
    if !more {
        // Only the last chosen one is kept.
        let _ = std::fs::remove_dir_all(folder);
        std::fs::create_dir_all(folder).map_err(io)?;
        std::fs::File::create(&path).map_err(io)?;
    }
    std::fs::OpenOptions::new().append(true).open(&path).map_err(io)?.write_all(part).map_err(io)?;
    Ok(path.to_string_lossy().into_owned())
}

/// One piece (base64) of a file somebody chose; `more`: it belongs behind the piece before. Returns the path for `upload_file` and the like.
#[tauri::command]
pub async fn keep_picked_file(name: String, part: String, more: bool) -> Result<String, String> {
    use base64::Engine;
    let part = base64::engine::general_purpose::STANDARD.decode(part.as_bytes()).map_err(|e| e.to_string())?;
    keep_in(&crate::commands::farder_data_dir().join("picked"), &name, &part, more)
}

/// Files that a former run left behind.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn clean() {
    let _ = std::fs::remove_dir_all(crate::commands::farder_data_dir().join("picked"));
    #[cfg(target_os = "android")]
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join("saved"));
}

#[cfg(test)]
mod tests {
    use super::keep_in;

    #[test]
    fn pieces_become_one_file_and_the_one_before_goes() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("picked");
        let a = keep_in(&f, "a.txt", b"one ", false).unwrap();
        assert_eq!(keep_in(&f, "a.txt", b"two", true).unwrap(), a);
        assert_eq!(std::fs::read(&a).unwrap(), b"one two");
        let b = keep_in(&f, "../../b.txt", b"x", false).unwrap();
        assert_eq!(std::path::Path::new(&b).parent(), Some(f.as_path()));
        assert_eq!(std::fs::read_dir(&f).unwrap().count(), 1);
        assert!(keep_in(&f, "never-begun.txt", b"x", true).is_err());
    }
}
