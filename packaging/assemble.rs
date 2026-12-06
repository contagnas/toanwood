mod installers;
mod linux;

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

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let site = args.next().ok_or("Missing release directory")?;
    let web = args.next().ok_or("Missing web build")?;
    let plist = args.next().ok_or("Missing app property list")?;
    let download_page = args.next().ok_or("Missing downloads page")?;
    let download_script = args.next().ok_or("Missing download page script")?;
    let linux_script = args.next().ok_or("Missing Linux install template")?;
    let starter_catalog = args.next().ok_or("Missing starter tone catalog builder")?;
    copy_tree(&web, &site)?;
    let runtime = site.join("runtime");
    fs::create_dir(&runtime)?;
    fs::copy(starter_catalog, runtime.join("starter-catalog"))?;
    let downloads = site.join("downloads");
    fs::create_dir(&downloads)?;
    fs::copy(download_page, downloads.join("index.html"))?;
    fs::copy(download_script, downloads.join("downloads.js"))?;
    let mut script = fs::read_to_string(linux_script)?;
    let mut intel = None;
    let mut arm = None;
    while let Some(platform) = args.next() {
        let engine = args.next().ok_or("Missing app binary")?;
        match platform.to_str().ok_or("Invalid target platform")? {
            platform if platform.starts_with("linux_") => {
                linux::package(&downloads, &mut script, platform, &engine)?;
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
    if script
        .lines()
        .any(|line| line.trim_start().starts_with('@'))
    {
        return Err("Missing Linux build for installer".into());
    }
    fs::write(site.join("install.sh"), script)?;
    Ok(())
}
