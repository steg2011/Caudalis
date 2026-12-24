use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

/// Replaces a file. After a crash at any moment there is either the old file or the new one,
/// whole. When this returns it is on disk.
pub fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut file = File::create(&new)?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    // The rename itself is in the directory.
    match path.parent() {
        Some(parent) if parent != Path::new("") => File::open(parent)?.sync_all(),
        _ => File::open(".")?.sync_all(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_a_file_and_leaves_nothing_else() {
        let dir = std::env::temp_dir().join(format!("caudalis-files-{}", crate::random()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("state");
        // Left by a crash.
        fs::write(dir.join("state.new"), b"half").unwrap();
        for contents in [&b"one"[..], b"", b"three"] {
            write_atomically(&path, contents).unwrap();
            assert_eq!(fs::read(&path).unwrap(), contents);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        }
        assert!(write_atomically(&dir.join("none/state"), b"x").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
