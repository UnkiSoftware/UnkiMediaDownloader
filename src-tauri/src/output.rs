use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn checked_output(stage: &Path, reported: &Path, extension: &str) -> io::Result<PathBuf> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or missing final media file",
        )
    };
    let parent = reported
        .parent()
        .filter(|path| path.is_absolute())
        .ok_or_else(invalid)?;
    let name = reported.file_name().ok_or_else(invalid)?;
    let path = stage.join(name);
    if parent.canonicalize()? != stage.canonicalize()?
        || path.extension().and_then(|suffix| suffix.to_str()) != Some(extension)
    {
        return Err(invalid());
    }
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid());
        }
    }
    Ok(path)
}

pub fn publish(source: &Path, out_dir: &Path) -> io::Result<PathBuf> {
    let name = source.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let stem = source.file_stem().ok_or(io::ErrorKind::InvalidInput)?;
    let extension = source.extension().ok_or(io::ErrorKind::InvalidInput)?;
    for attempt in 1..=10_000 {
        let mut dest_name = name.to_os_string();
        if attempt > 1 {
            dest_name = stem.to_os_string();
            dest_name.push(format!(" ({attempt})."));
            dest_name.push(extension);
        }
        let destination = out_dir.join(dest_name);
        match move_new(source, &destination) {
            Ok(()) => return Ok(destination),
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    || fs::symlink_metadata(&destination).is_ok() =>
            {
                continue
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many files with the same name",
    ))
}

#[cfg(windows)]
fn move_new(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let source = wide(source);
    let destination = wide(destination);
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_new(source: &Path, destination: &Path) -> io::Result<()> {
    fs::hard_link(source, destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_must_be_a_nonempty_media_file_in_this_stage() {
        let folder = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(folder.path()).unwrap();
        let real = stage.path().join("שלום Видео.mp4");
        fs::write(&real, b"fixture").unwrap();
        let unrelated = folder.path().join("שלום Видео.mp4");
        fs::write(&unrelated, b"existing").unwrap();
        assert!(checked_output(stage.path(), &real, "mp4").is_ok());
        assert!(checked_output(stage.path(), &real, "mp3").is_err());
        assert!(checked_output(stage.path(), &unrelated, "mp4").is_err());
        assert!(checked_output(stage.path(), &stage.path().join("missing.mp4"), "mp4").is_err());
    }

    #[test]
    fn parallel_publication_does_not_reuse_or_replace_existing_files() {
        let folder = tempfile::tempdir().unwrap();
        let first = tempfile::tempdir_in(folder.path()).unwrap();
        let second = tempfile::tempdir_in(folder.path()).unwrap();
        let name = "Видео (שלום).mp4";
        fs::write(folder.path().join(name), b"keep").unwrap();
        fs::write(first.path().join(name), b"first").unwrap();
        fs::write(second.path().join(name), b"second").unwrap();
        let (first_path, second_path) = std::thread::scope(|scope| {
            let concurrent =
                scope.spawn(|| publish(&first.path().join(name), folder.path()).unwrap());
            let second_path = publish(&second.path().join(name), folder.path()).unwrap();
            (concurrent.join().unwrap(), second_path)
        });
        assert_ne!(first_path, second_path);
        assert_eq!(fs::read(first_path).unwrap(), b"first");
        assert_eq!(fs::read(second_path).unwrap(), b"second");
        assert_eq!(fs::read(folder.path().join(name)).unwrap(), b"keep");
    }
}
