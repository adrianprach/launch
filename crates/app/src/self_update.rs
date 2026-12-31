//! Linux: puts a downloaded release in place of the running executable.
//!
//! The archive is checked against the checksum GitHub publishes for it before anything is
//! written, unpacked in this process, and renamed over the old file, so the executable is always
//! either the old version or the new one. The old one is kept in the data folder. Nothing is
//! spawned: to restart, [`restart_if_asked`] turns this process into the new version once the app
//! has shut down.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::updates::{Build, http_agent};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Far above a real release (about 16 MB packed, 45 MB unpacked).
const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;

/// The running executable, if replacing it is Launch's to do: it is not a development build, and
/// its folder is writable (a package manager's `/usr/bin` isn't).
pub(crate) fn replaceable_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    is_replaceable(&exe).then_some(exe)
}

fn is_replaceable(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    // Cargo marks the folders it builds into.
    if !exe.is_file() || dir.ancestors().any(|d| d.join("CACHEDIR.TAG").exists()) {
        return false;
    }
    let probe = temp_path(exe);
    let writable = File::create(&probe).is_ok();
    let _ = fs::remove_file(&probe);
    writable
}

/// Next to `exe`, so the final rename stays on one file system.
fn temp_path(exe: &Path) -> PathBuf {
    exe.with_file_name(format!(".launch-update-{}", std::process::id()))
}

/// Downloads `build`, checks it and replaces `exe`, keeping the old file as `backup`. Blocking,
/// so call it off the UI thread.
pub(crate) fn install(build: &Build, exe: &Path, backup: &Path) -> Result<(), String> {
    let archive = download(&build.url)?;
    if sha256_hex(&archive) != build.sha256 {
        return Err("the download doesn't match its checksum".to_owned());
    }
    replace(&archive, exe, backup)
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    http_agent(DOWNLOAD_TIMEOUT)
        .get(url)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_ARCHIVE_BYTES)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn replace(archive: &[u8], exe: &Path, backup: &Path) -> Result<(), String> {
    let temp = temp_path(exe);
    let result = unpack_binary(archive, &temp).and_then(|()| {
        if let Some(dir) = backup.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::copy(exe, backup)?;
        fs::rename(&temp, exe)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| e.to_string())
}

/// Writes the archive's `<top folder>/launch` to `to`, executable.
fn unpack_binary(archive: &[u8], to: &Path) -> io::Result<()> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries()? {
        let entry = entry?;
        let is_binary = {
            let path = entry.path()?;
            path.components().count() == 2 && path.file_name().is_some_and(|n| n == "launch")
        };
        if !is_binary || !entry.header().entry_type().is_file() {
            continue;
        }
        let size = entry.size();
        let mut file = File::create(to)?;
        let copied = io::copy(&mut entry.take(MAX_BINARY_BYTES), &mut file)?;
        if copied != size || size == 0 {
            return Err(io::Error::other(
                "the program in the download is incomplete",
            ));
        }
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
        file.flush()?;
        return file.sync_all();
    }
    Err(io::Error::other("the download has no program in it"))
}

/// The installed version to become when the app quits.
static RESTART: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn restart_after_quit(exe: PathBuf) {
    let _ = RESTART.set(exe);
}

/// The app's last step when it quits (`rune::fast_exit`), after everything is saved: becomes the
/// installed version if an update asked for that, keeping the process id and environment.
pub(crate) fn restart_if_asked() {
    if let Some(exe) = RESTART.get() {
        let why = std::process::Command::new(exe).exec();
        eprintln!("launch: updated, but couldn't restart: {why}");
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("launch-self-update-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (path, bytes) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, path, *bytes).expect("append");
        }
        tar.into_inner().expect("tar").finish().expect("gzip")
    }

    /// Serves `body` once over local HTTP and returns its address.
    fn serve_once(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!(
            "http://{}/launch.tar.gz",
            listener.local_addr().expect("addr")
        );
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&body);
        });
        url
    }

    #[test]
    fn installs_a_checked_download_and_keeps_the_old_version() {
        let dir = temp_dir("install");
        let exe = dir.join("launch");
        let backup = dir.join("data/launch-previous");
        fs::write(&exe, b"old").expect("old exe");
        let packed = archive(&[
            ("Launch-9.0.0-linux-x86_64/README.md", b"read me"),
            ("Launch-9.0.0-linux-x86_64/packaging/linux/launch", b"decoy"),
            ("Launch-9.0.0-linux-x86_64/launch", b"new version"),
        ]);
        let build = Build {
            sha256: sha256_hex(&packed),
            url: serve_once(packed),
        };
        install(&build, &exe, &backup).expect("install");
        assert_eq!(fs::read(&exe).expect("exe"), b"new version");
        assert_eq!(fs::read(&backup).expect("backup"), b"old");
        let mode = fs::metadata(&exe).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!temp_path(&exe).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_download_leaves_the_old_version_alone() {
        let dir = temp_dir("bad");
        let exe = dir.join("launch");
        let backup = dir.join("launch-previous");
        fs::write(&exe, b"old").expect("old exe");

        let build = Build {
            sha256: "0".repeat(64),
            url: serve_once(archive(&[("Launch/launch", b"tampered")])),
        };
        let why = install(&build, &exe, &backup).expect_err("checksum");
        assert!(why.contains("checksum"), "{why}");

        let packed = archive(&[("Launch/launch", &[7_u8; 100_000])]);
        for broken in [
            archive(&[("Launch/README.md", b"no program")]),
            packed[..packed.len() / 2].to_vec(),
            b"not an archive".to_vec(),
        ] {
            replace(&broken, &exe, &backup).expect_err("broken archive");
        }
        assert_eq!(fs::read(&exe).expect("exe"), b"old");
        assert!(!temp_path(&exe).exists());
        assert!(!backup.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_replaces_installed_copies_in_writable_folders() {
        // This test itself runs from cargo's target folder.
        assert_eq!(replaceable_exe(), None);
        assert!(!is_replaceable(Path::new("/proc/self/exe-nope")));

        let dir = temp_dir("target");
        let exe = dir.join("launch");
        fs::write(&exe, b"x").expect("exe");
        assert!(is_replaceable(&exe));
        assert!(!temp_path(&exe).exists());
        fs::write(dir.join("CACHEDIR.TAG"), b"").expect("tag");
        assert!(!is_replaceable(&exe));
        let _ = fs::remove_dir_all(&dir);
    }
}
