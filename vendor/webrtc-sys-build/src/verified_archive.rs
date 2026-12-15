use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

// Digests from the GitHub release asset metadata for livekit/rust-sdks
// webrtc-89d790b. A tag change requires a reviewed update to this table.
pub(super) fn expected_digest(tag: &str, triple: &str) -> Result<&'static str> {
    let digest = match (tag, triple) {
        ("webrtc-89d790b", "android-arm-release") => {
            "6d6fc019b8b5335d07cedd5138ffb3cffca0930d3d2efa4a2744d2bf69e3dda3"
        }
        ("webrtc-89d790b", "android-arm64-release") => {
            "81880a4cda27474497ac5277e841ae110ede73e81d0e767606de4bdace8ac82c"
        }
        ("webrtc-89d790b", "android-x64-release") => {
            "f10f1c7615906d56c41c6206805669d28f3c905ecca57e7b5ab624601655fb1d"
        }
        ("webrtc-89d790b", "ios-device-arm64-release") => {
            "b93f1b1971e46b2f48ab9db04969ab0028ce0d6219e56cf8a5be01ab2c8b2d5b"
        }
        ("webrtc-89d790b", "ios-simulator-arm64-release") => {
            "7e27e3903d958c3c999786e88ffdaa1e3b72201909775d4d25cf66dd62188b33"
        }
        ("webrtc-89d790b", "linux-arm64-release") => {
            "f716b10eade18dd11b03b9f93b50cee2ca2eec73b975a63f2ae9ea2a35706420"
        }
        ("webrtc-89d790b", "linux-x64-release") => {
            "b167adad5291cea0e4d66a0454d9d52d2ad714e6b0ed70f4410317d3ebde70c5"
        }
        ("webrtc-89d790b", "mac-arm64-release") => {
            "9f25fea48588deac18d68e120d18b33af7ef10f921f74b7c57f66b642262c348"
        }
        ("webrtc-89d790b", "mac-x64-release") => {
            "04eea79951eaefc1054099464f949f6dcfab9bc7460c16004811abc4f9ec15d4"
        }
        ("webrtc-89d790b", "win-arm64-release") => {
            "b07a3a23fc7f98a7335e0f2334767fa4f0ed1c505e120c9b28ce114fb6fe12f4"
        }
        ("webrtc-89d790b", "win-x64-release") => {
            "5c2349c960bae4f06f71c102f58552d0d09c912a142811acfcadfb7c883cbf58"
        }
        _ => bail!("no reviewed WebRTC digest for {tag}/{triple}"),
    };
    Ok(digest)
}

fn digest(mut reader: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn verify_archive(path: &Path, expected: &str) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        bail!("WebRTC archive is not a regular file: {}", path.display());
    }
    let actual = digest(fs::File::open(path)?)?;
    if actual != expected {
        bail!("WebRTC archive SHA-256 mismatch: {}", path.display());
    }
    Ok(())
}

// Check the extracted cache against the verified archive before using it. In
// particular, reject symlinks, extra files and missing files in a stale cache.
pub(super) fn verify_extracted(archive: &Path, root: &Path, triple: &str) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?)?;
    let mut files = HashSet::<PathBuf>::new();
    let mut dirs = HashSet::<PathBuf>::new();
    dirs.insert(PathBuf::new());
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        let name = PathBuf::from(
            entry
                .enclosed_name()
                .context("unsafe WebRTC archive path")?,
        );
        let relative = name
            .strip_prefix(triple)
            .context("unexpected WebRTC archive root")?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!("symlink in WebRTC archive: {}", name.display());
        }
        if entry.is_dir() {
            dirs.insert(relative.to_owned());
        } else if relative.as_os_str().is_empty() || !files.insert(relative.to_owned()) {
            bail!(
                "duplicate or invalid WebRTC archive entry: {}",
                name.display()
            );
        }
        for parent in relative.ancestors().skip(1) {
            dirs.insert(parent.to_owned());
        }
    }

    fn check_tree(
        root: &Path,
        relative: &Path,
        files: &mut HashSet<PathBuf>,
        dirs: &mut HashSet<PathBuf>,
    ) -> Result<()> {
        let path = root.join(relative);
        if !fs::symlink_metadata(&path)?.file_type().is_dir() || !dirs.remove(relative) {
            bail!("unexpected WebRTC cache directory: {}", path.display());
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let child = relative.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                check_tree(root, &child, files, dirs)?;
            } else if !kind.is_file() || !files.remove(&child) {
                bail!("unexpected WebRTC cache entry: {}", child.display());
            }
        }
        Ok(())
    }

    // Keep a second set of file names for the content comparison below.
    let mut remaining_files = files.clone();
    check_tree(root, Path::new(""), &mut remaining_files, &mut dirs)?;
    if !remaining_files.is_empty() || !dirs.is_empty() {
        bail!("WebRTC cache is missing archive entries");
    }
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = PathBuf::from(
            entry
                .enclosed_name()
                .context("unsafe WebRTC archive path")?,
        );
        let relative = name
            .strip_prefix(triple)
            .context("unexpected WebRTC archive root")?;
        let actual = digest(fs::File::open(root.join(relative))?)?;
        if actual != digest(entry)? {
            bail!("WebRTC cache content mismatch: {}", relative.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reviewed_assets_are_allowed() {
        assert_eq!(
            expected_digest("webrtc-89d790b", "linux-x64-release")
                .unwrap()
                .len(),
            64
        );
        assert!(expected_digest("webrtc-unknown", "linux-x64-release").is_err());
        assert!(expected_digest("webrtc-89d790b", "linux-x64-debug").is_err());
    }

    #[test]
    fn hashes_known_bytes() {
        assert_eq!(
            digest(&b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn rejects_changed_and_extra_cache_files() {
        use std::io::Write;
        let temp = std::env::temp_dir().join(format!(
            "webrtc-cache-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&temp).unwrap();
        let archive = temp.join("test.zip");
        let root = temp.join("root");
        fs::create_dir(&root).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("root/file.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"original").unwrap();
        zip.finish().unwrap();
        fs::write(root.join("file.txt"), b"original").unwrap();
        assert!(verify_extracted(&archive, &root, "root").is_ok());
        fs::write(root.join("file.txt"), b"changed").unwrap();
        assert!(verify_extracted(&archive, &root, "root").is_err());
        fs::write(root.join("file.txt"), b"original").unwrap();
        fs::write(root.join("extra.txt"), b"extra").unwrap();
        assert!(verify_extracted(&archive, &root, "root").is_err());
        fs::remove_dir_all(temp).unwrap();
    }
}
