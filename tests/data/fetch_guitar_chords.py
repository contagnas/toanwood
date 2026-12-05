#!/usr/bin/env python3
"""Reproduce the offline, CC-BY-4.0 real-guitar regression archive.

Not part of a build/test action: downloads are explicit fixture maintenance.
Requires Python's standard library and ffmpeg on PATH (or --ffmpeg).
"""
import argparse
import concurrent.futures
import hashlib
import io
import json
import pathlib
import subprocess
import tempfile
import urllib.parse
import urllib.request
import wave
import zipfile

REPO = "rodriler/isolated-guitar-chords"
REVISION = "07371b25b9cdd830638c4ffd5ed8b8a150d7f696"
PITCHES = {"C": 0, "C#": 1, "D": 2, "D#": 3, "E": 4, "F": 5,
           "F#": 6, "G": 7, "G#": 8, "A": 9, "A#": 10, "B": 11}


def get(url):
    with urllib.request.urlopen(url, timeout=60) as response:
        return response.read()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ffmpeg", default="ffmpeg")
    parser.add_argument("--output", type=pathlib.Path,
                        default=pathlib.Path(__file__).with_name("guitar-chords.zip"))
    args = parser.parse_args()
    if args.output.exists():
        parser.error(f"refusing to overwrite {args.output}; choose another --output")
    tree = json.loads(get(f"https://huggingface.co/api/datasets/{REPO}/tree/{REVISION}/data/Test?recursive=true&limit=1000"))
    classes = {}
    for item in tree:
        if item["type"] == "file" and item["path"].endswith(".wav"):
            label = item["path"].split("/")[2]
            if label != "Noise":
                classes.setdefault(label, []).append(item["path"])
    assert len(classes) == 24
    selections = [(label, sorted(paths)[index], split)
                  for label, paths in sorted(classes.items())
                  for index, split in [(0, "development"), (3, "held-out")]]

    def prepare(selection):
        label, path, split = selection
        url = f"https://huggingface.co/datasets/{REPO}/resolve/{REVISION}/{urllib.parse.quote(path, safe='/')}"
        original = get(url)
        with tempfile.TemporaryDirectory(prefix="toanwood-guitar-fixture-") as directory:
            source = pathlib.Path(directory) / "source.wav"
            target = pathlib.Path(directory) / "clip.wav"
            source.write_bytes(original)
            subprocess.run([args.ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error",
                            "-i", str(source), "-t", "5", "-af",
                            "aresample=12000:resampler=swr:dither_method=none",
                            "-ac", "1", "-c:a", "pcm_s16le", str(target)], check=True)
            clip = target.read_bytes()
        root = PITCHES[label.removesuffix("m")]
        quality = "minor" if label.endswith("m") else "major"
        name = f"{split}/{root:02}-{quality}.wav"
        with wave.open(io.BytesIO(clip)) as audio:
            duration = audio.getnframes() / audio.getframerate()
        metadata = dict(name=name, label=label, root=root, quality=quality, split=split,
                        source=url, source_sha256=hashlib.sha256(original).hexdigest(),
                        sha256=hashlib.sha256(clip).hexdigest(), duration=duration)
        return metadata, clip

    with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
        clips = list(pool.map(prepare, selections))
    manifest = dict(dataset=REPO, revision=REVISION, license="CC-BY-4.0",
                    adaptation="First up to 5 seconds; mono, 12000 Hz, PCM16; ffmpeg swresample, no dithering. No gain normalization.",
                    files=[metadata for metadata, _ in clips])
    with zipfile.ZipFile(args.output, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        def add(name, contents):
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o100644 << 16
            archive.writestr(info, contents)
        add("manifest.json", json.dumps(manifest, indent=2).encode())
        for metadata, clip in clips:
            add(metadata["name"], clip)
    print(f"{args.output}: {len(clips)} clips, {args.output.stat().st_size} bytes, SHA256 {hashlib.sha256(args.output.read_bytes()).hexdigest()}")


if __name__ == "__main__":
    main()
