use crate::Result;
use goblin::elf::{
    Elf,
    header::{EM_AARCH64, EM_X86_64},
};
use std::{fs, path::Path};

pub fn append_requirements(script: &mut String, arch: &str, executable: &Path) -> Result<()> {
    let binary = fs::read(executable)?;
    let elf = parse(&binary, arch)?;
    let interpreter = elf.interpreter.ok_or("Missing Linux interpreter")?;
    let loader = interpreter.rsplit('/').next().unwrap();
    let libraries = elf
        .libraries
        .iter()
        .copied()
        .filter(|library| *library != loader)
        .collect::<Vec<_>>();
    // The values are inserted into single-quoted assignments. Reject library
    // paths and characters that have special meaning in shell or LD_PRELOAD.
    let safe_name = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    if !interpreter.starts_with('/')
        || !interpreter.split('/').skip(1).all(safe_name)
        || libraries.is_empty()
        || !libraries.iter().all(|library| safe_name(library))
    {
        return Err("Unexpected Linux interpreter or library name".into());
    }

    let mut minimum = [0, 0, 0];
    let requirements = elf
        .verneed
        .as_ref()
        .ok_or("Missing Linux version requirements")?;
    for dependency in requirements {
        for version in &dependency {
            let name = elf
                .dynstrtab
                .get_at(version.vna_name)
                .ok_or("Missing ELF version name")?;
            let version = name
                .strip_prefix("GLIBC_")
                .ok_or("Unsupported Linux version requirement")?;
            let mut components = version.split('.');
            let major = components
                .next()
                .ok_or("Missing glibc major version")?
                .parse()?;
            let minor = components
                .next()
                .ok_or("Missing glibc minor version")?
                .parse()?;
            let patch = components.next().unwrap_or("0").parse()?;
            if components.next().is_some() {
                return Err("Invalid glibc version".into());
            }
            minimum = minimum.max([major, minor, patch]);
        }
    }
    let [major, minor, patch] = minimum;
    if major == 0 {
        return Err("No glibc versions found in Linux executable".into());
    }
    let version = format!("{major}.{minor}.{patch}");
    let libraries = libraries.join(" ");
    let arch = arch.to_ascii_uppercase();
    for (name, value) in [
        ("INTERPRETER", interpreter),
        ("LIBRARIES", libraries.as_str()),
        ("GLIBC", version.as_str()),
    ] {
        *script = script.replace(&format!("@{name}_{arch}@"), value);
    }
    Ok(())
}

pub fn verify_static(executable: &Path, arch: &str) -> Result<()> {
    let binary = fs::read(executable)?;
    let elf = parse(&binary, arch)?;
    if elf.interpreter.is_some() || !elf.libraries.is_empty() {
        return Err("The portable Linux download requires dynamic linking".into());
    }
    Ok(())
}

fn parse<'a>(binary: &'a [u8], arch: &str) -> Result<Elf<'a>> {
    let elf = Elf::parse(binary)?;
    let machine = match arch {
        "x86_64" => EM_X86_64,
        "aarch64" => EM_AARCH64,
        _ => return Err(format!("Unsupported Linux architecture {arch}").into()),
    };
    if !elf.is_64 || !elf.little_endian || elf.header.e_machine != machine {
        return Err(format!("Expected a little-endian ELF64 executable for {arch}").into());
    }
    Ok(elf)
}
