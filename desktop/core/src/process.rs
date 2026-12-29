//! Start a sidecar or its CLI without opening console windows on Windows.
use std::{ffi::OsStr, process::Command};

pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut cmd = Command::new(program);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(unix)]
    Command::new(program)
}

/// Strip inherited `COLLIESOCKET_*` and stray `MOLLY_*` overrides before applying Pack's managed env.
pub(crate) fn strip_colliesocket_env(cmd: &mut Command) -> &mut Command {
    for (key, _) in std::env::vars_os() {
        if let Some(name) = key.to_str() {
            if name.starts_with("COLLIESOCKET_") || name.starts_with("MOLLY_") {
                cmd.env_remove(&key);
            }
        }
    }
    cmd
}

pub(crate) fn colliesocket_command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = command(program);
    strip_colliesocket_env(&mut cmd);
    cmd
}

/// Backup processes get their explicit configuration and the Windows system directory.
pub(crate) fn clear_environment(cmd: &mut Command) -> &mut Command {
    cmd.env_clear();
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd
}
