"""Run from the repository root with uv run --no-project --with .tmp/spotdl-ref crates/tools/tests/tag_parity.py.

Set SDL_TEST_FFMPEG to the FFmpeg executable. Only generated silence and a solid color are used.
"""
import base64
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import Mock, patch

import mutagen
from mutagen.flac import Picture
from spotdl.types.song import Song
from spotdl.utils.metadata import embed_metadata


def dump(path):
    audio = mutagen.File(path)
    tags = {}
    covers = [pic.data for pic in getattr(audio, "pictures", [])]
    for key, value in audio.tags.items():
        if key.startswith("APIC:"):
            covers.append(value.data)
        elif key == "covr":
            covers.extend(bytes(pic) for pic in value)
        elif key == "metadata_block_picture":
            covers.extend(Picture(base64.b64decode(pic)).data for pic in value)
        elif key.startswith("SYLT:"):
            tags[key] = value.text
        else:
            tags[key] = str(value)
    return tags, covers


with TemporaryDirectory() as directory:
    root = Path(directory)
    ffmpeg = os.environ["SDL_TEST_FFMPEG"]
    subprocess.run(
        ["cargo", "test", "--locked", "-p", "sdl-tools", "--lib", "music::tests::local_audio_formats"],
        env=dict(os.environ, SDL_TEST_TAG_DUMP=directory),
        check=True,
    )
    fields = json.loads((root / "song.json").read_text(encoding="utf8"))
    song = Song.from_dict(dict(
        fields, artist=fields["artists"][0], duration=1, year=2025,
        song_id=fields["url"].split("/")[-1], cover_url="https://example.org/cover",
        lyrics="[00:00.00]Test annotation",
    ))
    cover = (root / "cover.png").read_bytes()
    for fmt in ("mp3", "flac", "m4a", "ogg", "opus", "wav"):
        reference = root / f"reference.{fmt}"
        subprocess.run([ffmpeg, "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc",
                        "-t", "0.2", str(reference)], check=True)
        with patch("spotdl.utils.metadata.requests.get", return_value=Mock(content=cover)), \
             patch("spotdl.utils.metadata.GlobalConfig.get_parameter", return_value=None):
            embed_metadata(reference, song)
        expected, pictures = dump(reference)
        actual, saved = dump(root / f"sample.{fmt}")
        assert actual == expected, (fmt, actual, expected)
        assert pictures == saved == [cover], fmt
        print(fmt, "OK")
