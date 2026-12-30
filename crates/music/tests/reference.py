"""Regenerate offline fixtures with uv run --no-project --with .tmp/spotdl-ref crates/music/tests/reference.py."""
import json
from dataclasses import asdict, replace
from pathlib import Path

from spotdl.types.result import Result
from spotdl.types.song import Song
from spotdl.utils.formatter import slugify, ratio
from spotdl.utils.matching import order_results

song = Song("Blue River", ["Test Artist"], "Test Artist", [], 1, 1, "Album",
            "Test Artist", 180, 2025, "2025", 1, 3, "3n3Ppam7vgaVa1iaRUc9Lp",
            False, "", "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp", None, None, None)
base = Result("youtube-music", "https://example.org/1", True, song.name, 180,
              song.artist, "1", artists=tuple(song.artists), album="Album")
cases = []
for candidate in (base, replace(base, duration=205), replace(base, name="River Blue"),
                  replace(base, name="Blue River Live"), replace(base, album="Other"),
                  replace(base, name="Blue Rivers"), replace(base, artists=("Other",))):
    cases.append([asdict(candidate), order_results([candidate], song).get(candidate)])
pairs = [("abc", "ab"), ("Blue River", "River Blue"), ("", "")]
texts = ["Don't Stop", "Beyoncé", "1,000 Miles", "Straße", "こんにちは世界", "カタカナ"]
fixture = dict(song=asdict(song), scores=cases, slugs={s: slugify(s) for s in texts},
               ratios=[[a, b, ratio(a, b)] for a, b in pairs])
Path(__file__).with_name("fixtures").joinpath("reference.json").write_text(
    json.dumps(fixture, ensure_ascii=False, indent=2) + "\n", encoding="utf8")
