//! Where Delete puts things, so they can be had back: your shaders and ISF / LUT files go to Phosphor's own
//! Archive folder, media files to the media archive folder (chosen in Media; Phosphor's Archive/Media until then).

use std::path::{Path, PathBuf};

/// Phosphor's own archive: shaders you made, ISF and LUT files.
pub fn shaders_dir() -> Option<PathBuf> {
    crate::show::storage_dir().map(|d| d.join("Archive").join("Shaders"))
}

/// Where deleted media files go: the folder chosen in Media, else Phosphor's Archive/Media.
pub fn media_dir(chosen: Option<&str>) -> Option<PathBuf> {
    chosen.filter(|c| !c.trim().is_empty()).map(PathBuf::from).or_else(|| crate::show::storage_dir().map(|d| d.join("Archive").join("Media")))
}

/// Moves `file` into `dir` (made if missing) under its own name, or "name 2.ext", "name 3.ext"… when that's taken.
/// Across disks it's copied, then the original removed. Returns where it went.
pub fn move_into(file: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = file.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?;
    let to = free_name(dir, Path::new(name));
    if std::fs::rename(file, &to).is_err() {
        // (Another disk, or iCloud refusing a rename: copy, and only then take the original away.)
        std::fs::copy(file, &to)?;
        if let Err(e) = std::fs::remove_file(file) {
            let _ = std::fs::remove_file(&to);
            return Err(e);
        }
    }
    Ok(to)
}

/// Moves files that belong together (an ISF shader and its vertex stage, "foo.fs" and "foo.vs") into `dir` under one
/// numbering, so they still pair there: "foo 2.fs" with "foo 2.vs". Returns where each went.
pub fn move_together(files: &[&Path], dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let stem = |p: &Path| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = |p: &Path| p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let target = |p: &Path, n: usize| if n < 2 { dir.join(format!("{}{}", stem(p), ext(p))) } else { dir.join(format!("{} {n}{}", stem(p), ext(p))) };
    let n = (1..).find(|&n| files.iter().all(|f| !target(f, n).exists())).unwrap_or(1);
    let mut out = Vec::new();
    for f in files {
        let to = target(f, n);
        if std::fs::rename(f, &to).is_err() {
            std::fs::copy(f, &to)?;
            if let Err(e) = std::fs::remove_file(f) {
                let _ = std::fs::remove_file(&to);
                return Err(e);
            }
        }
        out.push(to);
    }
    Ok(out)
}

/// Why `archive` can't take files from `watched` folders: it's one of them or inside one (the folder would bring an
/// archived file straight back into Media).
pub fn watched_problem(archive: &Path, watched: &[String]) -> Option<String> {
    watched.iter().find(|w| archive.starts_with(w)).map(|w| {
        let name = Path::new(w).file_name().map_or_else(|| w.clone(), |n| n.to_string_lossy().into_owned());
        format!("The archive can't be inside a watched folder (\"{name}\"): deleted files would come straight back. Choose another folder (Media › right-click a file › Choose the archive folder…)")
    })
}

/// `dir/name`, or the first free "stem N.ext" (N from 2).
fn free_name(dir: &Path, name: &Path) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| dir.join(format!("{stem} {n}{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_moves_in_and_a_taken_name_gets_a_number() {
        let root = std::env::temp_dir().join(format!("phosphor-archive-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (from, to) = (root.join("from"), root.join("Archive"));
        std::fs::create_dir_all(&from).unwrap();
        for _ in 0..2 {
            std::fs::write(from.join("clip.mov"), b"x").unwrap();
            super::move_into(&from.join("clip.mov"), &to).unwrap();
            assert!(!from.join("clip.mov").exists(), "it left where it was");
        }
        assert!(to.join("clip.mov").is_file() && to.join("clip 2.mov").is_file(), "the second keeps the first");
        assert!(super::move_into(&from.join("gone.mov"), &to).is_err(), "a missing file is an error");
        // A shader and its vertex stage keep one name: "foo 2.fs" with "foo 2.vs" when "foo.fs" is there.
        std::fs::write(to.join("foo.fs"), b"old").unwrap();
        std::fs::write(from.join("foo.fs"), b"f").unwrap();
        std::fs::write(from.join("foo.vs"), b"v").unwrap();
        let went = super::move_together(&[&from.join("foo.fs"), &from.join("foo.vs")], &to).unwrap();
        assert_eq!(went, [to.join("foo 2.fs"), to.join("foo 2.vs")]);
        // An archive in (or under) a watched folder is refused.
        let watched = vec![root.to_string_lossy().into_owned()];
        assert!(super::watched_problem(&to, &watched).is_some());
        assert!(super::watched_problem(&std::env::temp_dir().join("elsewhere-archive"), &watched).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
