use std::{
    fs::{self, File},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
};

use crate::Result;

const VERSION: &str = "0.2.4";
const NAME: &str = "ToanWood Local";
const ID: &str = "com.toanwood.local";

pub fn windows(downloads: &Path, executable: &Path, site: &Path) -> Result<()> {
    use embala_msi::{FileSpec, MsiArch, MsiSpec};
    let spec = MsiSpec {
        name: "toanwood".into(),
        display_name: NAME.into(),
        version: VERSION.into(),
        identifier: ID.into(),
        publisher: "ToanWood".into(),
        description: "Local guitar audio for ToanWood".into(),
        homepage: Some("https://toanwood.com/".into()),
        arch: MsiArch::X86_64,
        main_executable: "toanwood.exe".into(),
        files: [
            (executable.to_owned(), "toanwood.exe"),
            (site.join("LICENSE"), "LICENSE.txt"),
            (
                site.join("THIRD_PARTY_NOTICES.md"),
                "THIRD_PARTY_NOTICES.md",
            ),
        ]
        .into_iter()
        .map(|(src, dest)| FileSpec {
            src,
            dest: dest.into(),
        })
        .collect(),
        service: None,
        add_to_path: false,
        url_scheme: Some("toanwood".into()),
    };
    embala_msi::build(&spec, &downloads.join("toanwood-local-windows-x64.msi"))?;
    Ok(())
}

// Preserve the platform linker's Mach-O bytes and align each slice to 16 KiB.
fn universal(sources: [&Path; 2], output: &Path) -> Result<()> {
    const ALIGNMENT: u32 = 1 << 14;
    let mut file = File::create(output)?;
    file.write_all(&0xcafe_babeu32.to_be_bytes())?;
    file.write_all(&2u32.to_be_bytes())?;
    let mut next = ALIGNMENT;
    let mut slices = Vec::new();
    for (source, cpu) in sources.into_iter().zip([0x0100_0007u32, 0x0100_000c]) {
        let bytes = fs::read(source)?;
        if bytes.len() < 32
            || bytes[..4] != 0xfeed_facfu32.to_le_bytes()
            || bytes[4..8] != cpu.to_le_bytes()
        {
            return Err(format!("Unexpected Mach-O slice {}", source.display()).into());
        }
        let subtype = u32::from_le_bytes(bytes[8..12].try_into()?);
        let size = u32::try_from(bytes.len())?;
        for field in [cpu, subtype, next, size, ALIGNMENT.ilog2()] {
            file.write_all(&field.to_be_bytes())?;
        }
        slices.push((next, bytes));
        next = next
            .checked_add(size)
            .and_then(|end| end.checked_next_multiple_of(ALIGNMENT))
            .ok_or("Universal Mach-O exceeds 4 GiB")?;
    }
    for (offset, bytes) in slices {
        file.seek(io::SeekFrom::Start(u64::from(offset)))?;
        file.write_all(&bytes)?;
    }
    Ok(())
}

pub fn macos(
    site: &Path,
    downloads: &Path,
    plist: &Path,
    intel: &(PathBuf, PathBuf),
    arm: &(PathBuf, PathBuf),
) -> Result<()> {
    use embala_pkg::{FileSpec, PkgSpec};
    let engine = site.join(".macos-engine");
    let launcher = site.join(".macos-launcher");
    let manifest = site.join(".macos-info.plist");
    fs::write(
        &manifest,
        fs::read_to_string(plist)?.replace("@VERSION@", VERSION),
    )?;
    universal([&intel.0, &arm.0], &engine)?;
    universal([&intel.1, &arm.1], &launcher)?;
    let spec = PkgSpec {
        name: "toanwood-local".into(),
        display_name: NAME.into(),
        identifier: ID.into(),
        version: VERSION.into(),
        install_location: "/Applications".into(),
        enable_user_home: false,
        files: [
            ("Info.plist", manifest.clone(), 0o644),
            ("MacOS/ToanWoodLocal", launcher.clone(), 0o755),
            ("MacOS/toanwood", engine.clone(), 0o755),
            ("Resources/LICENSE", site.join("LICENSE"), 0o644),
            (
                "Resources/THIRD_PARTY_NOTICES.md",
                site.join("THIRD_PARTY_NOTICES.md"),
                0o644,
            ),
        ]
        .into_iter()
        .map(|(path, src, mode)| FileSpec {
            src,
            dest: format!("{NAME}.app/Contents/{path}"),
            mode: Some(mode),
        })
        .collect(),
        directories: vec![],
        scripts: None,
    };
    embala_pkg::build(&spec, &downloads.join("toanwood-local-macos.pkg"))?;
    fs::remove_file(engine)?;
    fs::remove_file(launcher)?;
    fs::remove_file(manifest)?;
    Ok(())
}
