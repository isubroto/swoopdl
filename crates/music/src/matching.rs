//! Local scoring and opt-in provider matching.
mod search;
use crate::{Song, metadata, text};
pub use search::{Match, SearchOptions, find, find_using, find_with};

pub fn similarity(a: &Song, b: &Song) -> f64 {
    let key = |s: &Song| text::slugify(&metadata::title(s));
    text::ratio(&key(a), &key(b))
}

use crate::{
    providers::Candidate,
    text::{ratio, slugify},
};

const FORBIDDEN: &[&str] = &[
    "bassboosted",
    "remix",
    "remastered",
    "remaster",
    "reverb",
    "bassboost",
    "live",
    "acoustic",
    "8daudio",
    "concert",
    "acapella",
    "slowed",
    "instrumental",
    "cover",
    "karaoke",
];

fn sorted_ratio(result: &str, reference: &str) -> f64 {
    let mut words: Vec<_> = result.split('-').collect();
    let mut base: Vec<_> = reference.split('-').collect();
    base.sort_unstable();
    words.sort_unstable();
    words.sort_by_key(|w| std::cmp::Reverse(base.iter().rposition(|x| x == w)));
    base.reverse();
    ratio(&words.join("-"), &base.join("-"))
}

fn fill(mut name: String, other: &str, artists: &[String]) -> String {
    let other = other.replace('-', "");
    for artist in artists {
        let key = artist.replace('-', "");
        if other.contains(&key) && !name.replace('-', "").contains(&key) {
            name.push('-');
            name.push_str(&key);
        }
    }
    name
}

fn artist_score(artists: &[String], row: &Candidate, title: &str) -> f64 {
    let Some(main) = artists.first() else {
        return 0.0;
    };
    let candidates: Vec<_> = row.artists.iter().map(|s| slugify(s)).collect();
    let author = slugify(&row.author);
    let mut score = candidates.first().map_or(0., |s| ratio(main, s));
    if artists.len() > 1 {
        let combined = format!("-{}-{}-", candidates.join("-"), title);
        let mut other = 0.;
        for artist in &artists[1..] {
            other += if combined.contains(&format!("-{artist}-")) {
                100.
            } else {
                candidates
                    .iter()
                    .map(|a| ratio(artist, a))
                    .fold(0., f64::max)
            };
        }
        if candidates.len() == 1 && combined.contains(&format!("-{main}-")) {
            score = 100.;
        }
        score = (score + other / (artists.len() - 1) as f64) / 2.;
    }
    if !row.verified && score <= 50. {
        score = score.max(ratio(main, &author));
        if score <= 70. {
            let title = title.replace('-', "");
            let found = artists
                .iter()
                .filter(|a| title.contains(&a.replace('-', "")))
                .count();
            score = score.max(100. * found as f64 / artists.len() as f64);
        }
    } else if row.verified && score <= 70. {
        for artist in artists {
            if title.contains(artist) {
                score += 5.;
            }
        }
        score = score.max(sorted_ratio(&candidates.join("-"), &artists.join("-")));
    }
    score.min(100.)
}

pub fn score(song: &Song, row: &Candidate, isrc: bool) -> Option<f64> {
    score_with_query(song, row, isrc, None)
}

fn score_with_query(song: &Song, row: &Candidate, isrc: bool, query: Option<&str>) -> Option<f64> {
    let name = slugify(&song.name);
    let title = slugify(&row.name);
    let flat = title.replace('-', "");
    if !name
        .split('-')
        .any(|word| !word.is_empty() && flat.contains(word))
    {
        return None;
    }
    let artists: Vec<_> = song.artists.iter().map(|s| slugify(s)).collect();
    let artist = artist_score(&artists, row, &title);
    let slider = row.source == crate::providers::sliderkz::NAME;
    if !slider && artist < 70. {
        return None;
    }
    let mut similarity = sorted_ratio(&title, &name);
    if similarity <= 75. {
        let reference = if row.verified {
            name.clone()
        } else {
            query.map_or_else(|| slugify(&metadata::title(song)), slugify)
        };
        let result = fill(title, &reference, &artists);
        let reference = fill(reference, &result, &artists);
        similarity = similarity.max(sorted_ratio(&result, &reference));
    }
    let compact = name.replace('-', "");
    for &word in FORBIDDEN {
        if flat.contains(word) && !compact.contains(word) {
            similarity -= 15.;
        }
    }
    if similarity <= 60. {
        return None;
    }
    let mut total = (artist + similarity) / 2.;
    if row.verified
        && !isrc
        && let Some(album) = row.album.as_deref().filter(|a| !a.is_empty())
    {
        let album_score = song
            .fields
            .get("album_name")
            .and_then(|a| a.as_str())
            .map_or(0., |a| ratio(&slugify(a), &slugify(album)));
        if album_score <= 80. {
            total = (total + album_score) / 2.;
        }
    }
    let duration = song.fields.get("duration").and_then(|v| v.as_f64())?;
    let time = 100. * (-0.1 * (duration - row.duration).abs()).exp();
    if time < 25. || (time < 50. && total < 75.) {
        return None;
    }
    if (!isrc && total <= 85.) || slider {
        total = (total + time) / 2.;
        if row.explicit.is_some_and(|e| e != song.explicit) {
            total -= 5.;
        }
    }
    Some(total.min(100.))
}

/// Preserve spotDL 4.6's last-candidate fallback when all near matches have equal views.
pub fn best<'a>(
    song: &Song,
    rows: &'a [Candidate],
    isrc: bool,
    verified: bool,
    filter: bool,
) -> Option<(&'a Candidate, f64)> {
    let mut eligible = rows.iter().filter(|r| !verified || r.verified);
    if !filter {
        return eligible.next().map(|r| (r, 100.));
    }
    if isrc
        && let mut candidates = eligible.clone()
        && let Some(only) = candidates.next()
        && candidates.next().is_none()
        && only.verified
    {
        return Some((only, 100.));
    }
    let ranked: Vec<_> = eligible
        .filter_map(|r| Some((r, score(song, r, isrc)?)))
        .collect();
    select(ranked, isrc)
}

fn select(mut ranked: Vec<(&Candidate, f64)>, isrc: bool) -> Option<(&Candidate, f64)> {
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let top = *ranked.first()?;
    ranked.retain(|r| top.1 - r.1 <= 8.);
    if ranked.len() == 1 || (isrc && top.1 > 80.) {
        return Some(top);
    }
    let views = ranked.iter().map(|(r, _)| r.views.unwrap_or_default());
    let low = views.clone().min()?;
    let high = views.max()?;
    if low == high {
        return ranked.pop();
    }
    ranked
        .into_iter()
        .map(|(r, s)| {
            let boost = 15. * (r.views.unwrap_or_default() - low) as f64 / (high - low) as f64;
            (r, (s + boost).min(100.))
        })
        .reduce(|a, b| if b.1 > a.1 { b } else { a })
}
