"""Regenerate with uv run --no-project --with .tmp/spotdl-ref --with pyyaml crates/music/tests/reference.py."""
import json
from dataclasses import asdict, replace
from pathlib import Path
from unittest.mock import Mock

import yaml
from ytmusicapi import YTMusic
from spotdl.providers.audio.ytmusic import YouTubeMusic
from spotdl.utils.ffmpeg import _build_ffmpeg_arguments

from spotdl.types.result import Result
from spotdl.types.song import Song
from spotdl.utils.formatter import create_file_name, ratio, slugify
from spotdl.utils.matching import order_results

song = Song("Blue River", ["Test Artist"], "Test Artist", [], 1, 1, "Album",
            "Test Artist", 180, 2025, "2025", 1, 3, "3n3Ppam7vgaVa1iaRUc9Lp",
            False, "", "https://open.spotify.com/track/3n3Ppam7vgaVa1iaRUc9Lp", None, None, None)
base = Result("youtube-music", "https://example.org/1", True, song.name, 180,
              song.artist, "1", artists=tuple(song.artists), album="Album")
cases = []
for candidate in (base, replace(base, duration=205), replace(base, name="River Blue"),
                  replace(base, name="Blue River Live"), replace(base, album="Other"),
                  replace(base, name="Blue Rivers"), replace(base, artists=("Other",)),
                  replace(base, name="Blue River (Remix)"), replace(base, explicit=True),
                  replace(base, album=None), replace(base, album="Other", explicit=True)):
    cases.append([asdict(candidate), order_results([candidate], song).get(candidate)])
pairs = [("abc", "ab"), ("Blue River", "River Blue"), ("", "")]
texts = ["Don't Stop", "Beyoncé", "1,000 Miles", "Straße", "こんにちは世界", "カタカナ"]
fixture = dict(song=asdict(song), scores=cases, slugs={s: slugify(s) for s in texts},
               ratios=[[a, b, ratio(a, b)] for a, b in pairs])
template = "{title}.{output-ext}"
fixture["filenames"] = [
    [title, create_file_name(replace(song, name=title), template, "mp3").as_posix()]
    for title in ["...Ready For It?", "...", "Don't Stop", "Beyoncé", "こんにちは世界"]
]


def ranking(label, track, query, rows):
    # Run the real provider adapter without initializing downloaders or fetching views.
    provider = YouTubeMusic.__new__(YouTubeMusic)
    provider.client = Mock()
    provider.client.search.return_value = rows
    # Mirror the Rust parser's integer-only view input for offline tie breaking.
    counts = {row["videoId"]: int(row["views"]) for row in rows
              if str(row.get("views", "")).isascii() and str(row.get("views", "")).isdigit()}
    provider.get_views = lambda url: counts.get(url.split("v=")[-1], 0)
    results = provider.get_results(query) if rows else []
    views = {row["videoId"]: row.get("view_count") for row in rows}
    results = [replace(r, views=views[r.result_id]) for r in results]
    scores = order_results(results, track)
    best, score = provider.get_best_result(scores) if scores else (None, None)
    return dict(label=label, song=asdict(track), query=query, rows=rows,
                isrc=query == track.isrc,
                scores=[[r.result_id, scores.get(r)] for r in results],
                url=best.url if best else None, score=score)


def public_page(value):
    """Preserve the nested search layout without profile, session or tracking fields."""
    if isinstance(value, list):
        return [public_page(item) for item in value]
    if isinstance(value, dict):
        allowed = {
            "contents", "tabbedSearchResultsRenderer", "tabs", "tabRenderer", "content",
            "sectionListRenderer", "itemSectionRenderer", "musicShelfRenderer",
            "musicCardShelfRenderer", "musicResponsiveListItemRenderer", "flexColumns",
            "musicResponsiveListItemFlexColumnRenderer", "title", "subtitle", "text",
            "runs", "navigationEndpoint", "watchEndpoint", "videoId", "browseEndpoint",
            "browseId", "watchEndpointMusicSupportedConfigs", "watchEndpointMusicConfig",
            "musicVideoType", "playlistItemData", "badges", "musicInlineBadgeRenderer",
        }
        return {key: public_page(item) for key, item in value.items() if key in allowed}
    return value


def recorded_searches():
    path = Path(".tmp/spotdl-ref/tests/providers/audio/cassettes/test_ytmusic/test_ytm_search.yaml")
    track = replace(song, name="Nobody Else", artists=["Abstrakt"], artist="Abstrakt",
                    album_name="Nobody Else", album_artist="Abstrakt", duration=162.406,
                    isrc="GB2LD2210007", song_id="0kx3ml8bdAYrQtcIwvkhp8",
                    url="https://open.spotify.com/track/0kx3ml8bdAYrQtcIwvkhp8")
    client = YTMusic(language="de")
    seen = set()
    for entry in yaml.safe_load(path.read_bytes())["interactions"]:
        if "/search?" not in entry["request"]["uri"]:
            continue
        request = json.loads(entry["request"]["body"])
        params = request.get("params", "")
        kind = {"": "isrc", "EgWKAQII": "songs", "EgWKAQIQ": "videos"}[params[:8]]
        if kind in seen:
            continue
        seen.add(kind)
        response = json.loads(entry["response"]["body"]["string"])
        client._send_request = Mock(return_value=response)
        # Only the first page. Keep public search fields, never headers or tracking data.
        page = client.search(request["query"], filter=None if kind == "isrc" else kind, limit=1)
        keys = ("title", "videoId", "resultType", "duration", "duration_seconds", "isExplicit", "views")
        rows = []
        for item in page:
            row = {key: item[key] for key in keys if key in item}
            row["artists"] = [{"name": a["name"]} for a in item.get("artists") or []]
            if item.get("album"):
                row["album"] = {"name": item["album"]["name"]}
            rows.append(row)
        case = ranking(kind, track, request["query"], rows)
        case["page"] = public_page(response)
        yield case
    assert seen == {"songs", "videos", "isrc"}


duet = replace(song, artists=["Test Artist", "Guest"], isrc="GB2LD2210007")
first = dict(videoId="first", title=song.name, artists=[{"name": a} for a in duet.artists],
             resultType="song", duration="3:00", isExplicit=False, view_count=10)
last = dict(first, videoId="last")
fixture["searches"] = [
    *recorded_searches(),
    ranking("equal views", duet, song.name, [first, last]),
    ranking("higher views", duet, song.name, [dict(first, view_count=20), last]),
    ranking("isrc tie", duet, duet.isrc, [first, last]),
]

fixture["ffmpeg"] = []
for source, fmt, rate in [("wav", "mp3", "192k"), ("wav", "mp3", "2"),
                          ("wav", "flac", None), ("wav", "ogg", None),
                          ("wav", "opus", None), ("wav", "m4a", None),
                          ("webm", "opus", None), ("m4a", "m4a", None)]:
    output = Path("output." + fmt)
    args = _build_ffmpeg_arguments(("input." + source, source), output, fmt, rate)
    args[-1] = output.name  # Strip the machine-specific absolute path.
    fixture["ffmpeg"].append(dict(source=source, format=fmt, bitrate=rate, args=args))

Path(__file__).with_name("fixtures").joinpath("reference.json").write_text(
    json.dumps(fixture, ensure_ascii=False, indent=2) + "\n", encoding="utf8", newline="\r\n")
