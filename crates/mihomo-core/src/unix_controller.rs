//! Mihomo sets its socket to 0666. Access control belongs to the containing directory.
use std::{
    fs::{self, DirBuilder},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

pub struct UnixController(PathBuf);

impl UnixController {
    #[cfg(target_os = "linux")]
    pub fn user() -> io::Result<Self> {
        let uid = unsafe { libc::geteuid() };
        for path in ["/run", "/run/user"] {
            trusted_system_dir(Path::new(path))?;
        }
        let runtime = Path::new("/run/user").join(uid.to_string());
        private_dir(&runtime, uid)?;
        Self::prepare(&runtime.join(aurelix_shared::USER_IPC_DIR_NAME), uid)
    }

    #[cfg(target_os = "linux")]
    pub fn helper() -> io::Result<Self> {
        if unsafe { libc::geteuid() } != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        trusted_system_dir(Path::new("/run"))?;
        Self::prepare(Path::new("/run/aurelix-private"), 0)
    }

    #[cfg(any(target_os = "linux", test))]
    fn prepare(directory: &Path, uid: u32) -> io::Result<Self> {
        match DirBuilder::new().mode(0o700).create(directory) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
        private_dir(directory, uid)?;
        let path = directory.join("aurelix-core.sock");
        if path.as_os_str().as_bytes().len() >= 100 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match fs::symlink_metadata(&path) {
            Ok(m) if !m.file_type().is_socket() || m.uid() != uid => {
                return Err(io::ErrorKind::PermissionDenied.into())
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    #[cfg(target_os = "linux")]
    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn private_dir(path: &Path, uid: u32) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn trusted_system_dir(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[test]
    fn restricts_access_and_rejects_substitution() {
        let temp = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let dir = temp.path().join("private");
        let uid = unsafe { libc::geteuid() };
        let socket = UnixController::prepare(&dir, uid).unwrap();
        assert_eq!(socket.path(), dir.join("aurelix-core.sock"));
        fs::write(socket.path(), b"").unwrap();
        assert!(UnixController::prepare(&dir, uid).is_err());
        fs::remove_file(socket.path()).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(UnixController::prepare(&dir, uid).is_err());
        let alias = temp.path().join("alias");
        symlink(&dir, &alias).unwrap();
        assert!(UnixController::prepare(&alias, uid).is_err());
    }
}
