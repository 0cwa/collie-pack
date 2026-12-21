//! Files created by Pack inherit the verified private directory ACL on Windows.
use std::fs;
#[cfg(unix)]
use std::{io, path::Path};

pub fn file_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true);
    options
}

#[cfg(unix)]
pub fn directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(windows)]
pub fn directory(path: &std::path::Path) -> std::io::Result<()> {
    collie_windows_private_files::create_private_dir(path).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("private directory {}: {error}", path.display()),
        )
    })
}
