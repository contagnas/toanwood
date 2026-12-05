#!/usr/bin/env python3
"""Cut deterministic, MIDI-labelled Guitar-TECHS electric DI test fixtures.

Maintenance only, never invoked by Bazel. Requires the two original Zenodo
chord archives, Python's standard library, and ffmpeg. See guitar-techs.md.
"""
import argparse
import collections
import hashlib
import io
import json
import pathlib
import struct
import subprocess
import tempfile
import wave
import zipfile

RECORD = "https://zenodo.org/records/14963133"
SOURCES = {
    "P1": "be9ef8bbdceb1912d565254e607a6d94",
    "P2": "eb6f74dd19162237189281688ad7ad2e",
}
QUALITIES = {
    "maj": ("major", [0, 4, 7]),
    "min": ("minor", [0, 3, 7]),
    "dim": ("diminished", [0, 3, 6]),
    "aug": ("augmented", [0, 4, 8]),
    "7": ("dominant-seventh", [0, 4, 7, 10]),
    "Maj7": ("major-seventh", [0, 4, 7, 11]),
    "m7": ("minor-seventh", [0, 3, 7, 10]),
    "m7b5": ("half-diminished", [0, 3, 6, 10]),
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def vlq(data, pos):
    value = 0
    for _ in range(4):
        byte = data[pos]
        pos += 1
        value = (value << 7) | (byte & 127)
        if byte < 128:
            return value, pos
    raise ValueError("invalid MIDI variable-length quantity")


def midi_events(data):
    """Format 0/1 PPQN MIDI: merge tracks, honour tempo, preserve note identity.

    Handles running status, velocity-zero note-offs, metadata and SysEx. MIDI
    controller/program messages are skipped, not mistaken for notes. Reject
    SMPTE/type-2 files rather than silently assign incorrect times.
    """
    assert data[:4] == b"MThd"
    size = int.from_bytes(data[4:8], "big")
    fmt, tracks, division = struct.unpack_from(">HHH", data, 8)
    assert fmt in (0, 1) and 0 < division < 0x8000
    pos = 8 + size
    events = []
    for track in range(tracks):
        assert data[pos:pos + 4] == b"MTrk"
        size = int.from_bytes(data[pos + 4:pos + 8], "big")
        end = pos + 8 + size
        pos += 8
        tick = 0
        running = None
        while pos < end:
            delta, pos = vlq(data, pos)
            tick += delta
            status = data[pos]
            if status >= 128:
                pos += 1
                if status < 0xF0:
                    running = status
            else:
                assert running is not None
                status = running
            if status == 0xFF:
                kind = data[pos]
                length, pos = vlq(data, pos + 1)
                payload = data[pos:pos + length]
                pos += length
                if kind == 0x51:
                    assert length == 3
                    events.append((tick, "tempo", int.from_bytes(payload, "big")))
            elif status in (0xF0, 0xF7):
                running = None
                length, pos = vlq(data, pos)
                pos += length
            else:
                kind = status >> 4
                assert 8 <= kind <= 14
                length = 1 if kind in (12, 13) else 2
                payload = data[pos:pos + length]
                assert len(payload) == length and all(x < 128 for x in payload)
                pos += length
                if kind in (8, 9):
                    identity = (track, status & 15, payload[0])
                    on = kind == 9 and payload[1] > 0
                    events.append((tick, "on" if on else "off", identity))
        assert pos == end
    assert pos == len(data)
    seconds = 0.0
    previous = 0
    tempo = 500000
    result = []
    # Stable sort preserves same-track ordering for retriggered notes.
    for tick, kind, value in sorted(events, key=lambda event: event[0]):
        seconds += (tick - previous) * tempo / division / 1e6
        previous = tick
        if kind == "tempo":
            tempo = value
        else:
            result.append((seconds, kind, value))
    return result


def spans(events):
    """Maximal spans of unchanged active pitch classes, including silence."""
    grouped = collections.defaultdict(list)
    for time, kind, identity in events:
        grouped[time].append((kind, identity))
    active = collections.Counter()
    result = []
    times = sorted(grouped)
    for i, time in enumerate(times[:-1]):
        for kind, identity in grouped[time]:
            if kind == "on":
                active[identity] += 1
            elif active[identity]:
                active[identity] -= 1
        notes = sorted({identity[2] for identity, count in active.items() if count})
        classes = sorted({note % 12 for note in notes})
        end = times[i + 1]
        if result and result[-1]["pitch_classes"] == classes:
            result[-1]["end"] = end
        else:
            result.append(dict(start=time, end=end, midi_notes=notes,
                               pitch_classes=classes))
    return result


def select(data, intervals):
    selected = {}
    for span in spans(midi_events(data)):
        classes = span["pitch_classes"]
        roots = [root for root in range(12)
                 if sorted((root + step) % 12 for step in intervals) == classes]
        key = tuple(classes)
        # Leave 150 ms at either boundary for the documented <=100 ms skew.
        # The first qualifying span per pitch-class set, never detector score.
        if roots and span["end"] - span["start"] >= 2.3 and key not in selected:
            selected[key] = dict(span, roots=roots, start_seconds=span["start"] + 0.15)
    return sorted(selected.values(), key=lambda span: span["roots"][0])


def self_test():
    def midi(track, extra=b""):
        tracks = [track] + ([extra] if extra else [])
        return (b"MThd" + struct.pack(">IHHH", 6, len(tracks) - 1, len(tracks), 480)
                + b"".join(b"MTrk" + struct.pack(">I", len(t)) + t for t in tracks))
    # 480 ticks at default tempo, then a 1-second quarter note. Running status
    # velocity-zero offs, program changes, another track and SysEx are covered.
    track = (b"\x00\xc0\x01\x00\x90\x3c\x40\x83\x60\x3c\x00"
             b"\x00\xff\x51\x03\x0f\x42\x40\x00\x90\x40\x40"
             b"\x83\x60\x80\x40\x00\x00\xf0\x02\x01\xf7\x00\xff\x2f\x00")
    events = midi_events(midi(track, b"\x00\x91\x43\x40\x87\x40\x81\x43\x00"))
    assert [(round(t, 3), kind, identity[2]) for t, kind, identity in events] == [
        (0.0, "on", 60), (0.0, "on", 67), (0.5, "off", 60),
        (0.5, "on", 64), (1.5, "off", 64), (1.5, "off", 67)]
    assert [span["pitch_classes"] for span in spans(events)] == [[0, 7], [4, 7]]
    # Staggered strum, then a duplicate octave: stable pitch classes merge;
    # they must not count an extra chord tone or split the qualifying span.
    events = [(0.0, "on", (0, 0, 60)), (0.1, "on", (1, 1, 64)),
              (0.2, "on", (2, 2, 67)), (1.0, "on", (3, 3, 72)),
              (1.1, "off", (0, 0, 60)), (3.0, "off", (1, 1, 64))]
    complete = spans(events)[-1]
    assert complete["pitch_classes"] == [0, 4, 7]
    assert complete["start"] == 0.2 and complete["end"] == 3.0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=pathlib.Path)
    parser.add_argument("--ffmpeg", default="ffmpeg")
    parser.add_argument("--output", type=pathlib.Path,
                        default=pathlib.Path(__file__).with_name("guitar-techs.zip"))
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    self_test()
    if args.self_test:
        print("MIDI parser self-test passed")
        return
    if args.source_dir is None:
        parser.error("--source-dir must contain the original P1/P2_chords.zip archives")
    if args.output.exists():
        parser.error(f"refusing to overwrite {args.output}")
    manifest = dict(dataset="Guitar-TECHS", source=RECORD, license="CC-BY-4.0",
                    ffmpeg_version=subprocess.check_output(
                        [args.ffmpeg, "-version"], text=True).splitlines()[0],
                    adaptation="First MIDI-labelled stable span per pitch-class set in each selected track; start +150 ms; 2 seconds, source channel 0 to mono 12000 Hz PCM16, swresample without dithering; no gain normalization.",
                    sources=[], tracks=[], files=[])
    clips = []
    for player, expected_md5 in SOURCES.items():
        path = args.source_dir / f"{player}_chords.zip"
        md5, sha = hashlib.md5(), hashlib.sha256()
        with path.open("rb") as source:
            while block := source.read(1024 * 1024):
                md5.update(block)
                sha.update(block)
        if md5.hexdigest() != expected_md5:
            raise ValueError(f"source checksum mismatch: {path}")
        url = f"{RECORD}/files/{path.name}?download=1"
        manifest["sources"].append(dict(player=player, url=url, md5=expected_md5,
                                        sha256=sha.hexdigest()))
        with zipfile.ZipFile(path) as archive, tempfile.TemporaryDirectory(
                prefix="toanwood-guitar-techs-") as directory:
            for group in ["Set1", "Set2", "Drop3"]:
                for code, (quality, intervals) in QUALITIES.items():
                    if group == "Drop3" and len(intervals) != 4:
                        continue
                    stem = f"{group}_{code}"
                    midi_path = f"{player}_chords/midi/midi_{stem}.mid"
                    audio_path = f"{player}_chords/audio/directinput/directinput_{stem}.wav"
                    midi = archive.read(midi_path)
                    chosen = select(midi, intervals)
                    source = pathlib.Path(directory) / "source.wav"
                    original = archive.read(audio_path)
                    source.write_bytes(original)
                    with wave.open(io.BytesIO(original)) as audio:
                        channels = audio.getnchannels()
                        rate = audio.getframerate()
                    track = dict(player=player, group=group, quality=quality,
                                 audio_path=audio_path, audio_sha256=digest(original),
                                 audio_channels=channels, audio_rate=rate, selected_channel=0,
                                 midi_path=midi_path, midi_sha256=digest(midi),
                                 selected=len(chosen), expected=4 if code == "aug" else 12)
                    manifest["tracks"].append(track)
                    clips.append((f"annotations/{player}_{stem}.mid", midi))
                    for span in chosen:
                        start = span["start_seconds"]
                        target = pathlib.Path(directory) / "clip.wav"
                        subprocess.run([args.ffmpeg, "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
                                        "-ss", f"{start:.9f}", "-i", str(source), "-t", "2",
                                        "-af", "pan=mono|c0=c0,aresample=12000:resampler=swr:dither_method=none",
                                        "-ac", "1", "-c:a", "pcm_s16le", str(target)], check=True)
                        clip = target.read_bytes()
                        name = f"{player}/{group}/{span['roots'][0]:02}-{quality}.wav"
                        metadata = dict(name=name, player=player, group=group, quality=quality,
                                        roots=span["roots"], pitch_classes=span["pitch_classes"],
                                        midi_notes=span["midi_notes"], start_seconds=start,
                                        stable_start=span["start"], stable_end=span["end"],
                                        audio_path=audio_path, midi_path=midi_path,
                                        sha256=digest(clip), duration=2.0,
                                        score_start=0.6, score_end=1.8)
                        manifest["files"].append(metadata)
                        clips.append((name, clip))
                    print(f"{player} {stem}: {len(chosen)}/{track['expected']} pitch-class sets", flush=True)
    with zipfile.ZipFile(args.output, "x", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for name, contents in [("manifest.json", json.dumps(manifest, indent=2).encode())] + clips:
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o100644 << 16
            archive.writestr(info, contents)
    print(f"{args.output}: {len(manifest['files'])} clips, SHA256 {digest(args.output.read_bytes())}")


if __name__ == "__main__":
    main()
