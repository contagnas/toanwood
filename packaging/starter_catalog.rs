use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CAPTURE_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Default, Deserialize)]
struct Metadata {
    name: Option<String>,
    gear_model: Option<String>,
    gear_type: Option<String>,
    modeled_by: Option<String>,
    license: Option<String>,
}

#[derive(Deserialize)]
struct Nam {
    metadata: Option<Metadata>,
}

#[derive(Serialize)]
struct Catalog {
    tones: Vec<Tone>,
}

#[derive(Serialize)]
struct Tone {
    title: String,
    slot: u8,
    creator: String,
    license: String,
    variants: Vec<Variant>,
}

#[derive(Serialize)]
struct Variant {
    name: String,
    sha256: String,
}

fn riff_chunks(mut rest: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let header = rest.get(..8)?;
        let size = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        let contents = rest.get(8..)?;
        let chunk = contents.get(..size)?;
        rest = contents.get(size + size % 2..).unwrap_or_default();
        Some((&header[..4], chunk))
    })
}

fn wave_metadata(wav: &[u8]) -> Result<Metadata> {
    if !wav.starts_with(b"RIFF") || wav.get(8..12) != Some(b"WAVE") {
        return Err("Invalid WAV header".into());
    }
    let mut metadata = Metadata::default();
    for info in riff_chunks(&wav[12..])
        .filter_map(|(tag, chunk)| (tag == b"LIST").then_some(chunk)?.strip_prefix(b"INFO"))
    {
        for (tag, value) in riff_chunks(info) {
            let field = match tag {
                b"INAM" => &mut metadata.name,
                b"IPRD" => &mut metadata.gear_model,
                b"IART" => &mut metadata.modeled_by,
                b"IGNR" => &mut metadata.gear_type,
                b"ICOP" => &mut metadata.license,
                _ => continue,
            };
            *field = Some(
                String::from_utf8_lossy(value)
                    .trim_end_matches('\0')
                    .trim()
                    .to_owned(),
            );
        }
    }
    Ok(metadata)
}

fn package(root: &Path, output: &Path) -> Result<()> {
    let mut groups = BTreeMap::<_, Vec<Variant>>::new();
    let files = output.join("files");
    fs::create_dir_all(&files)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let format = path.extension().and_then(|ext| ext.to_str());
        let Some(extension @ ("nam" | "wav")) = format else {
            continue;
        };
        let file = fs::metadata(&path)?;
        if !file.is_file() || file.len() == 0 || file.len() > CAPTURE_LIMIT {
            return Err(format!("Invalid starter tone size for {}", path.display()).into());
        }
        let data = fs::read(&path)?;
        let wav = extension == "wav";
        let metadata = if wav {
            wave_metadata(&data)
        } else {
            serde_json::from_slice::<Nam>(&data)
                .map(|model| model.metadata.unwrap_or_default())
                .map_err(Into::into)
        }
        .map_err(|error| format!("Could not catalog {}: {error}", path.display()))?;
        let fallback = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = metadata
            .name
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| fallback.into_owned());
        let title = metadata
            .gear_model
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| name.clone());
        let gear = metadata.gear_type.unwrap_or_default().to_ascii_lowercase();
        let slot = match (wav, gear.as_str()) {
            (true, "reverb" | "space") => 3,
            (true, _) => 2,
            (false, "pedal" | "outboard") => 0,
            (false, "studio") if title.to_ascii_lowercase().contains("enhancer") => 0,
            (false, _) => 1,
        };
        let sha256 = format!("{:x}", Sha256::digest(&data));
        fs::write(files.join(format!("{sha256}.{extension}")), data)?;
        groups
            .entry((
                slot,
                title,
                metadata.modeled_by.unwrap_or_default(),
                metadata.license.unwrap_or_default(),
            ))
            .or_default()
            .push(Variant { name, sha256 });
    }
    if groups.is_empty() {
        return Err("The starter tone directory is empty".into());
    }
    let catalog = Catalog {
        tones: groups
            .into_iter()
            .map(|((slot, title, creator, license), mut variants)| {
                variants.sort_by(|left, right| {
                    (&left.name, &left.sha256).cmp(&(&right.name, &right.sha256))
                });
                Tone {
                    title,
                    slot,
                    creator,
                    license,
                    variants,
                }
            })
            .collect(),
    };
    serde_json::to_writer(fs::File::create(output.join("catalog.json"))?, &catalog)?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let input = args.next().ok_or("Missing starter tone input directory")?;
    let output = args.next().ok_or("Missing starter tone output directory")?;
    package(&input, &output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_info_after_odd_length_audio_is_indexed() {
        let wav =
            b"RIFF\x2c\0\0\0WAVEdata\x01\0\0\0\0\0LIST\x16\0\0\0INFOINAM\x0a\0\0\0Room Test\0";
        let metadata = wave_metadata(wav).unwrap();
        assert_eq!(metadata.name.as_deref(), Some("Room Test"));
    }
}
