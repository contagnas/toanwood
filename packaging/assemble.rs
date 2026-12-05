mod installers;

use sha2::{Digest, Sha256};
use std::{
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &path)?;
        } else {
            fs::copy(entry.path(), path)?;
        }
    }
    Ok(())
}

fn static_linux_download(downloads: &Path, arch: &str, engine: &Path) -> Result<()> {
    let binary = fs::read(engine)?;
    // Both supported Linux architectures use little-endian ELF64. A static
    // executable has no interpreter and no shared library dependencies.
    if binary.len() < 64 || &binary[..7] != b"\x7fELF\x02\x01\x01" {
        return Err("Expected a little-endian ELF64 executable".into());
    }
    let word = |offset| u16::from_le_bytes(binary[offset..offset + 2].try_into().unwrap());
    let first_header = u64::from_le_bytes(binary[32..40].try_into()?) as usize;
    let header_size = usize::from(word(54));
    let header_count = usize::from(word(56));
    let end = first_header
        .checked_add(header_size * header_count)
        .filter(|end| *end <= binary.len())
        .ok_or("Invalid ELF program header table")?;
    if header_size < 56 || header_count == 0 {
        return Err("Missing ELF program headers".into());
    }
    for header in binary[first_header..end].chunks_exact(header_size) {
        match u32::from_le_bytes(header[..4].try_into()?) {
            3 => return Err("The portable Linux download has an ELF interpreter".into()),
            2 => {
                let start = u64::from_le_bytes(header[8..16].try_into()?) as usize;
                let size = u64::from_le_bytes(header[32..40].try_into()?) as usize;
                let dynamic = start
                    .checked_add(size)
                    .and_then(|end| binary.get(start..end))
                    .ok_or("Invalid ELF dynamic section")?;
                for entry in dynamic.chunks_exact(16) {
                    match u64::from_le_bytes(entry[..8].try_into()?) {
                        0 => break,
                        1 => {
                            return Err("The portable Linux download needs a shared library".into());
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    fs::copy(
        engine,
        downloads.join(format!("toanwood-local-linux-{arch}")),
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let site = args.next().ok_or("Missing release directory")?;
    let web = args.next().ok_or("Missing web build")?;
    let plist = args.next().ok_or("Missing app property list")?;
    let download_page = args.next().ok_or("Missing downloads page")?;
    let download_script = args.next().ok_or("Missing download page script")?;
    let linux_script = args.next().ok_or("Missing Linux install template")?;
    copy_tree(&web, &site)?;
    let downloads = site.join("downloads");
    fs::create_dir(&downloads)?;
    fs::copy(download_page, downloads.join("index.html"))?;
    fs::copy(download_script, downloads.join("downloads.js"))?;
    let mut intel = None;
    let mut arm = None;
    while let Some(platform) = args.next() {
        let engine = args.next().ok_or("Missing app binary")?;
        match platform.to_str().ok_or("Invalid target platform")? {
            "linux_musl_x86_64" | "linux_musl_aarch64" => {
                let arch = platform.to_str().unwrap().trim_start_matches("linux_musl_");
                static_linux_download(&downloads, arch, &engine)?;
            }
            "linux_x86_64" | "linux_aarch64" => {
                let arch = platform.to_str().unwrap().trim_start_matches("linux_");
                fs::copy(
                    engine,
                    downloads.join(format!("toanwood-local-linux-{arch}-system-audio")),
                )?;
            }
            "windows_x86_64" => {
                installers::windows(&downloads, &engine, &site)?;
            }
            "macos_x86_64" | "macos_aarch64" => {
                let launcher = args.next().ok_or("Missing macOS launcher")?;
                if platform == Path::new("macos_x86_64") {
                    intel = Some((engine, launcher));
                } else {
                    arm = Some((engine, launcher));
                }
            }
            _ => return Err(format!("Unknown target platform {}", platform.display()).into()),
        }
    }
    installers::macos(
        &site,
        &downloads,
        &plist,
        &intel.ok_or("Missing Intel Mac build")?,
        &arm.ok_or("Missing Apple silicon build")?,
    )?;
    let mut script = fs::read_to_string(linux_script)?;
    for (name, placeholder) in [
        ("x86_64", "@SHA256_X86_64@"),
        ("aarch64", "@SHA256_AARCH64@"),
        ("x86_64-system-audio", "@SHA256_SYSTEM_X86_64@"),
        ("aarch64-system-audio", "@SHA256_SYSTEM_AARCH64@"),
    ] {
        let executable = downloads.join(format!("toanwood-local-linux-{name}"));
        script = script.replace(
            placeholder,
            &format!("{:x}", Sha256::digest(fs::read(executable)?)),
        );
    }
    fs::write(site.join("install.sh"), script)?;
    Ok(())
}
