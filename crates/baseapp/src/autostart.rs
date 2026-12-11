//! Start Huddle when the user signs in.
//!
//! The state always comes from the OS, never from saved preferences: the `Run` registry value on
//! Windows and the XDG autostart entry on Linux. Inside a Flatpak the entry is written by the
//! Background portal, inside a Snap by snapd from the app's own config dir.

/// Whether this platform can start Huddle on login.
pub fn supported() -> bool {
    cfg!(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "freebsd"
    ))
}

/// Whether Huddle is currently set to start on login.
pub fn enabled() -> bool {
    imp::enabled()
}

/// Turns starting on login on or off, returning the state the OS ended up in.
pub async fn set_enabled(enabled: bool) -> anyhow::Result<bool> {
    imp::set_enabled(enabled).await
}

#[cfg(target_os = "windows")]
mod imp {
    use anyhow::{Context as _, bail};
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Where Task Manager records entries the user switched off.
    const APPROVED: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: &str = "Huddle";

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn enabled() -> bool {
        let (run, approved, name) = (wide(RUN), wide(APPROVED), wide(NAME));
        // SAFETY: every pointer is a NUL-terminated UTF-16 string or a correctly sized buffer.
        unsafe {
            let present = RegGetValueW(
                HKEY_CURRENT_USER,
                run.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                null_mut(),
                null_mut(),
            ) == ERROR_SUCCESS;
            if !present {
                return false;
            }
            let mut flags = [0u8; 12];
            let mut size = flags.len() as u32;
            let status = RegGetValueW(
                HKEY_CURRENT_USER,
                approved.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_BINARY,
                null_mut(),
                flags.as_mut_ptr().cast::<c_void>(),
                &mut size,
            );
            // An odd first byte means the user disabled the entry in Task Manager.
            status != ERROR_SUCCESS || size == 0 || flags[0] & 1 == 0
        }
    }

    fn delete(key: &str) -> anyhow::Result<()> {
        let (key, name) = (wide(key), wide(NAME));
        // SAFETY: both arguments are NUL-terminated UTF-16 strings.
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            bail!("registry error {status}");
        }
        Ok(())
    }

    pub async fn set_enabled(enabled: bool) -> anyhow::Result<bool> {
        if enabled {
            let exe = std::env::current_exe().context("could not find the Huddle executable")?;
            let command = wide(&format!("\"{}\"", exe.display()));
            let (run, name) = (wide(RUN), wide(NAME));
            // SAFETY: the data pointer and its byte length describe `command`, terminator included.
            let status = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    run.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    command.as_ptr().cast::<c_void>(),
                    (command.len() * 2) as u32,
                )
            };
            if status != ERROR_SUCCESS {
                bail!("registry error {status}");
            }
            // Clear a Task Manager "disabled" mark so the entry really runs.
            delete(APPROVED)?;
        } else {
            delete(RUN)?;
            delete(APPROVED)?;
        }
        Ok(self::enabled())
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod imp {
    use anyhow::Context as _;
    use std::path::{Path, PathBuf};

    /// The entry file name snapd looks for (`autostart:` in snapcraft.yaml) and plain installs use.
    const ENTRY: &str = "huddle.desktop";
    const FLATPAK_ID: &str = "io.github.nolight132.huddle";

    enum Sandbox {
        None,
        Flatpak(String),
        Snap(PathBuf),
    }

    fn sandbox() -> Sandbox {
        if Path::new("/.flatpak-info").exists() {
            let id = std::env::var("FLATPAK_ID").unwrap_or_else(|_| FLATPAK_ID.to_owned());
            return Sandbox::Flatpak(id);
        }
        if std::env::var_os("SNAP_NAME").is_some()
            && let Some(data) = std::env::var_os("SNAP_USER_DATA")
        {
            return Sandbox::Snap(PathBuf::from(data));
        }
        Sandbox::None
    }

    fn entry_path(sandbox: &Sandbox) -> Option<PathBuf> {
        match sandbox {
            // The portal writes into the host's config dir, which the sandbox sees read-only
            // under the real home directory rather than under its own XDG_CONFIG_HOME.
            Sandbox::Flatpak(id) => {
                Some(dirs::home_dir()?.join(format!(".config/autostart/{id}.desktop")))
            }
            Sandbox::Snap(data) => Some(data.join(".config/autostart").join(ENTRY)),
            Sandbox::None => Some(dirs::config_dir()?.join("autostart").join(ENTRY)),
        }
    }

    pub fn enabled() -> bool {
        let Some(path) = entry_path(&sandbox()) else {
            return false;
        };
        let Ok(entry) = std::fs::read_to_string(path) else {
            return false;
        };
        !entry.lines().map(str::trim).any(|line| {
            line.eq_ignore_ascii_case("Hidden=true")
                || line.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
        })
    }

    /// Quotes one Exec argument as the Desktop Entry spec asks.
    fn exec_arg(arg: &str) -> String {
        let mut quoted = String::from("\"");
        for ch in arg.chars() {
            match ch {
                '"' | '`' | '$' | '\\' => {
                    quoted.push('\\');
                    quoted.push(ch);
                }
                '%' => quoted.push_str("%%"),
                _ => quoted.push(ch),
            }
        }
        quoted.push('"');
        // The string-value escape applies on top of the Exec quoting.
        quoted.replace('\\', "\\\\")
    }

    fn command() -> anyhow::Result<String> {
        // An AppImage runs from a temporary mount; launch the image itself.
        if let Some(image) = std::env::var_os("APPIMAGE") {
            return Ok(exec_arg(&image.to_string_lossy()));
        }
        let exe = std::env::current_exe().context("could not find the Huddle executable")?;
        let exe = exe.to_string_lossy();
        // After a package upgrade the running binary reads as "… (deleted)".
        let exe = exe.strip_suffix(" (deleted)").unwrap_or(&exe);
        // Packaged installs are on PATH; naming the command survives upgrades and moves.
        let path = Path::new(exe);
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            if ["/usr/bin", "/usr/local/bin", "/bin"]
                .iter()
                .any(|bin| dir == Path::new(bin))
            {
                return Ok(name.to_string_lossy().into_owned());
            }
        }
        Ok(exec_arg(exe))
    }

    fn write_entry(path: &Path, exec: &str) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("could not create {}", dir.display()))?;
        }
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Huddle\nComment=Matrix chat client\nExec={exec}\nIcon=huddle\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        );
        std::fs::write(path, entry).with_context(|| format!("could not write {}", path.display()))
    }

    fn remove_entry(path: &Path) -> anyhow::Result<()> {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(error).with_context(|| format!("could not remove {}", path.display()))
            }
            _ => Ok(()),
        }
    }

    pub async fn set_enabled(enabled: bool) -> anyhow::Result<bool> {
        let sandbox = sandbox();
        if let Sandbox::Flatpak(_) = sandbox {
            // The sandbox cannot write the host's autostart dir; the portal does it for us.
            use ashpd::desktop::background::Background;
            let response = Background::request()
                .reason(i18n::t!("settings-autostart-reason").as_ref())
                .auto_start(enabled)
                .command(["huddle"])
                .send()
                .await
                .context("the background portal is unavailable")?
                .response()
                .context("the background request was declined")?;
            return Ok(response.auto_start());
        }
        let path = entry_path(&sandbox).context("could not find the config directory")?;
        if enabled {
            // snapd launches the app itself from this entry; name the snap command.
            let exec = match sandbox {
                Sandbox::Snap(_) => "huddle".to_owned(),
                _ => command()?,
            };
            write_entry(&path, &exec)?;
        } else {
            remove_entry(&path)?;
        }
        Ok(self::enabled())
    }

    #[cfg(test)]
    mod tests {
        use super::exec_arg;

        #[test]
        fn exec_arguments_are_quoted() {
            assert_eq!(exec_arg("/opt/huddle"), "\"/opt/huddle\"");
            assert_eq!(exec_arg("/a b/100%"), "\"/a b/100%%\"");
            assert_eq!(exec_arg("/a$b"), "\"/a\\\\$b\"");
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "freebsd")))]
mod imp {
    pub fn enabled() -> bool {
        false
    }

    pub async fn set_enabled(_enabled: bool) -> anyhow::Result<bool> {
        anyhow::bail!("starting on login is not supported on this platform")
    }
}
