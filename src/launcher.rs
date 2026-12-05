//! Per-user desktop registration for the fixed launch URL.

use toanwood::Result;

#[cfg(target_os = "linux")]
pub fn register() -> Result<()> {
    let dirs = directories::BaseDirs::new().ok_or("No user data directory is available.")?;
    std::fs::create_dir_all(dirs.config_dir())?;
    let executable = std::env::current_exe()?;
    let path = executable
        .to_str()
        .filter(|path| !path.contains('%') && !path.chars().any(char::is_control))
        .ok_or("Move ToanWood to a location with a standard file name, then try again.")?;
    let mut quoted = String::new();
    for ch in path.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(ch);
            }
            _ => quoted.push(ch),
        }
    }
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=ToanWood Local\nExec=\"{quoted}\" %u\n\
         Icon=audio-card\nTerminal=false\nCategories=AudioVideo;Audio;\n\
         MimeType=x-scheme-handler/toanwood;\n"
    );
    let destination = dirs.data_dir().join("applications/toanwood-local.desktop");
    crate::settings::write_private_file(&destination, |file| {
        use std::io::Write;
        Ok(file.write_all(entry.as_bytes())?)
    })?;
    const ENTRY: &str = "toanwood-local.desktop";
    const SCHEME: &str = "x-scheme-handler/toanwood";
    let status = std::process::Command::new("xdg-mime")
        .args(["default", ENTRY, SCHEME])
        .status()?;
    if !status.success() {
        return Err("The desktop could not set ToanWood as the launch link handler.".into());
    }
    let current = std::process::Command::new("xdg-mime")
        .args(["query", "default", SCHEME])
        .output()?;
    if !current.status.success() || String::from_utf8_lossy(&current.stdout).trim() != ENTRY {
        return Err("The desktop did not register the ToanWood launch link.".into());
    }
    Ok(())
}

#[cfg(windows)]
pub fn register() -> Result<()> {
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};

    let executable = std::env::current_exe()?;
    let registry =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or("No Windows system directory.")?)
            .join("System32/reg.exe");
    let key = r"HKCU\Software\Classes\toanwood";
    let command_key = format!(r"{key}\shell\open\command");
    let command = format!("\"{}\" \"%1\"", executable.display());
    for (path, name, value) in [
        (key, ["", "/ve"], "URL:ToanWood Local"),
        (key, ["/v", "URL Protocol"], ""),
        (&command_key, ["", "/ve"], command.as_str()),
    ] {
        let output = Command::new(&registry)
            .args(["add", path])
            .args(name.into_iter().filter(|name| !name.is_empty()))
            .args(["/t", "REG_SZ", "/d", value, "/f"])
            .creation_flags(0x08000000)
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "Windows couldn’t register the launch link. {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn register() -> Result<()> {
    Err("Open the ToanWood Local application bundle to set up browser launch.".into())
}
