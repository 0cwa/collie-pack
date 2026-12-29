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

/// Match `COLLIESOCKET_*` and `MOLLY_*` prefixes case-insensitively, matching Figment's `Env` provider.
pub(crate) fn is_colliesocket_env_key(key: &OsStr) -> bool {
    let bytes = key.as_encoded_bytes();
    bytes
        .get(..13)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"COLLIESOCKET_"))
        || bytes
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"MOLLY_"))
}

/// Strip inherited `COLLIESOCKET_*` and stray `MOLLY_*` overrides before applying Pack's managed env.
pub(crate) fn strip_colliesocket_env(cmd: &mut Command) -> &mut Command {
    for (key, _) in std::env::vars_os() {
        if is_colliesocket_env_key(&key) {
            cmd.env_remove(&key);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colliesocket_env_prefix_matching_is_case_insensitive() {
        for matched in [
            "COLLIESOCKET_WEBSERVER",
            "colliesocket_allowed_endpoints",
            "collieSocket_Foo",
            "MOLLY_WEBSERVER",
            "molly_allowed_endpoints",
            "Molly_Port",
            "mOlLy_1",
        ] {
            assert!(
                is_colliesocket_env_key(OsStr::new(matched)),
                "expected {matched} to be stripped"
            );
        }
        for ignored in [
            "PATH",
            "MOLLY",
            "COLLIESOCKET",
            "MY_MOLLY_VAR",
            "X_COLLIESOCKET_PORT",
        ] {
            assert!(
                !is_colliesocket_env_key(OsStr::new(ignored)),
                "expected {ignored} to remain untouched"
            );
        }
    }
}
