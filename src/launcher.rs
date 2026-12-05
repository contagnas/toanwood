//! Per-user desktop registration for the fixed launch URL.

use toanwood::Result;

const ENTRY: &str = "toanwood-local.desktop";
const SCHEME: &str = "x-scheme-handler/toanwood";

pub fn register() -> Result<()> {
    use std::{io::Write, process::Command};

    let dirs = directories::BaseDirs::new().ok_or("No user data directory is available.")?;
    std::fs::create_dir_all(dirs.config_dir())?;
    let executable = std::env::current_exe()?;
    let path = executable
        .to_str()
        .filter(|path| !path.contains('%') && !path.chars().any(char::is_control))
        .ok_or("Move ToanWood to a location with a standard file name, then try again.")?;
    // Generic xdg-open uses the first word of Exec as the executable.
    let command = if path
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c))
    {
        path.to_owned()
    } else {
        let mut quoted = String::from("\"");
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
        quoted.push('"');
        quoted
    };
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=ToanWood Local\nExec={command} %u\n\
         Icon=audio-card\nTerminal=false\nCategories=AudioVideo;Audio;\n\
         MimeType={SCHEME};\n"
    );
    let applications = dirs.data_dir().join("applications");
    crate::settings::write_private_file(&applications.join(ENTRY), |file| {
        Ok(file.write_all(entry.as_bytes())?)
    })?;
    refresh_mime_cache(&applications)?;
    let configured = Command::new("xdg-mime")
        .args(["default", ENTRY, SCHEME])
        .output()?;
    let current = Command::new("xdg-mime")
        .args(["query", "default", SCHEME])
        .output()?;
    if !current.status.success() || String::from_utf8_lossy(&current.stdout).trim() != ENTRY {
        let details = String::from_utf8_lossy(&configured.stderr);
        return Err(format!(
            "The desktop did not register the ToanWood launch link. {}",
            details.trim()
        )
        .into());
    }
    Ok(())
}

fn refresh_mime_cache(applications: &std::path::Path) -> Result<()> {
    use std::{fs, io, io::Write, process::Command};

    if Command::new("update-desktop-database")
        .arg(applications)
        .output()
        .is_ok_and(|output| output.status.success())
    {
        return Ok(());
    }

    // GIO and the desktop portal use this cache even when mimeapps.list is
    // managed by the OS. Register our entry when the cache updater is absent.
    let cache = applications.join("mimeinfo.cache");
    let contents = match fs::read_to_string(&cache) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut lines: Vec<_> = contents.lines().map(str::to_owned).collect();
    let header = "[MIME Cache]";
    let start = lines
        .iter()
        .position(|line| line.trim() == header)
        .unwrap_or_else(|| {
            lines.push(header.to_owned());
            lines.len() - 1
        });
    let mapping = lines[start + 1..]
        .iter_mut()
        .take_while(|line| !line.trim_start().starts_with('['))
        .find(|line| {
            line.split_once('=')
                .is_some_and(|(key, _)| key.trim() == SCHEME)
        });
    if let Some(line) = mapping {
        let (_, handlers) = line.split_once('=').unwrap();
        let handlers = handlers
            .split(';')
            .map(str::trim)
            .filter(|id| !id.is_empty());
        if handlers.clone().next() == Some(ENTRY) {
            return Ok(());
        }
        let mut updated = format!("{SCHEME}={ENTRY};");
        for handler in handlers.filter(|id| *id != ENTRY) {
            updated.push_str(handler);
            updated.push(';');
        }
        *line = updated;
    } else {
        lines.insert(start + 1, format!("{SCHEME}={ENTRY};"));
    }
    crate::settings::write_private_file(&cache, |file| {
        for line in lines {
            writeln!(file, "{line}")?;
        }
        Ok(())
    })
}
