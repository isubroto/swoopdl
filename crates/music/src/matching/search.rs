use super::{score_with_query, select};
use crate::{
    Result, Song, metadata,
    providers::{Candidate, Filter, Live, NAMES, SearchBackend, SearchProvider, ytmusic},
    text,
};
use anyhow::{bail, ensure};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct SearchOptions<'a> {
    pub search_query: Option<&'a str>,
    pub only_verified_results: bool,
    pub dont_filter_results: bool,
}

#[derive(Debug, serde::Serialize)]
pub struct Match {
    pub candidate: Candidate,
    pub url: String,
    pub score: f64,
}

pub async fn find(
    song: &Song,
    audio: &[String],
    options: &SearchOptions<'_>,
) -> Result<Option<Match>> {
    struct Native;
    impl SearchBackend for Native {}
    find_using(song, audio, options, &Native).await
}

/// Use the host's managed yt-dlp for providers requiring flat playlist search.
pub async fn find_using(
    song: &Song,
    audio: &[String],
    options: &SearchOptions<'_>,
    backend: &dyn SearchBackend,
) -> Result<Option<Match>> {
    let live = audio
        .iter()
        .map(|name| {
            let Some(&name) = NAMES.iter().find(|&&n| n == name) else {
                bail!("Live search unavailable for {name}")
            };
            Ok(Live { name, backend })
        })
        .collect::<Result<Vec<_>>>()?;
    let providers = live
        .iter()
        .map(|provider| -> &dyn SearchProvider {
            if provider.name == ytmusic::NAME {
                &ytmusic::YouTubeMusic
            } else {
                provider
            }
        })
        .collect::<Vec<_>>();
    find_with(song, &providers, options).await
}

pub async fn find_with(
    song: &Song,
    providers: &[&dyn SearchProvider],
    options: &SearchOptions<'_>,
) -> Result<Option<Match>> {
    ensure!(!providers.is_empty(), "Select an audio provider");
    let custom = options
        .search_query
        .filter(|q| !q.is_empty())
        .map(|q| text::search_query(song, q))
        .transpose()?;
    let query = custom
        .clone()
        .unwrap_or_else(|| metadata::title(song).to_lowercase());
    let mut failure = None;
    for provider in providers {
        match search(*provider, song, &query, custom.as_deref(), options).await {
            Ok(Some(found)) => return Ok(Some(found)),
            Ok(None) => {}
            Err(err) => failure = Some(err),
        }
    }
    match failure {
        Some(err) => Err(err),
        None => Ok(None),
    }
}

async fn search(
    provider: &dyn SearchProvider,
    song: &Song,
    query: &str,
    custom: Option<&str>,
    options: &SearchOptions<'_>,
) -> Result<Option<Match>> {
    let eligible = |row: &Candidate| !options.only_verified_results || row.verified;
    let found = |row: &Candidate, score| {
        Some(Match {
            url: provider.watch_url(row),
            candidate: row.clone(),
            score,
        })
    };
    let mut isrc_urls = HashSet::new();
    // A failed supplemental pass must not discard valid song matches.
    let mut pass_error = None;
    let mut recover = |error| {
        if !provider.independent_passes() {
            return Err(error);
        }
        pass_error = Some(error);
        Ok(Vec::new())
    };
    if custom.is_none()
        && let Some(code) = song
            .fields
            .get("isrc")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
    {
        let mut rows = provider
            .search(code, Filter::Isrc)
            .await
            .or_else(&mut recover)?;
        rows.retain(eligible);
        if let [only] = rows.as_slice()
            && only.verified
        {
            return Ok(found(only, 100.));
        }
        isrc_urls.extend(rows.iter().map(|row| provider.watch_url(row)));
        // ISRC uses the highest raw score, even when normal filtering is off.
        if let Some((row, score)) = super::best(song, &rows, true, false, true)
            && score > 80.
        {
            return Ok(found(row, score));
        }
    }

    let mut all = Vec::new();
    let mut views = HashMap::new();
    for filter in [Filter::Songs, Filter::Videos] {
        let mut rows = provider.search(query, filter).await.or_else(&mut recover)?;
        rows.retain(eligible);
        if let Some(row) = rows
            .iter()
            .find(|r| isrc_urls.contains(&provider.watch_url(r)))
        {
            return Ok(found(row, 100.));
        }
        if options.dont_filter_results {
            if let Some(first) = rows.first() {
                return Ok(found(first, 100.));
            }
            continue;
        }
        let start = all.len();
        for row in rows {
            if let Some(score) = score_with_query(song, &row, false, custom)
                && !all.iter().any(|(previous, _)| previous == &row)
            {
                all.push((row, score));
            }
        }
        let page = &mut all[start..];
        if page.iter().any(|(row, _)| row.verified)
            && let Some((row, score)) = rank(provider, page, &mut views).await
            && row.verified
            && score >= 80.
        {
            return Ok(found(row, score));
        }
    }
    if all.is_empty()
        && let Some(error) = pass_error
    {
        return Err(error);
    }
    Ok(rank(provider, &mut all, &mut views)
        .await
        .and_then(|(row, score)| found(row, score)))
}

async fn rank<'a>(
    provider: &dyn SearchProvider,
    rows: &'a mut [(Candidate, f64)],
    views: &mut HashMap<String, u64>,
) -> Option<(&'a Candidate, f64)> {
    let top = rows
        .iter()
        .map(|(_, score)| *score)
        .max_by(f64::total_cmp)?;
    let mut close: Vec<_> = rows
        .iter_mut()
        .filter(|(_, score)| top - *score <= 8.)
        .collect();
    if close.len() > 1 {
        for (row, _) in &mut close {
            if row.views.is_none() {
                let count = match views.get(&row.result_id) {
                    Some(count) => *count,
                    None => {
                        let count = provider.views(&row.result_id).await.unwrap_or_default();
                        views.insert(row.result_id.clone(), count);
                        count
                    }
                };
                row.views = Some(count);
            }
        }
    }
    select(
        close
            .into_iter()
            .map(|(row, score)| (&*row, *score))
            .collect(),
        false,
    )
}
