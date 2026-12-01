use super::*;

impl ResourceSearch {
    pub(super) async fn movie(
        &self,
        query: &Search,
        deadline: Instant,
    ) -> Result<Vec<Resource>, Error> {
        let mut url = provider_url(&self.movies, "list_movies.json")?;
        url.query_pairs_mut()
            .append_pair("query_term", query.q.trim())
            .append_pair("limit", &query.limit().to_string());
        if let Some(quality) = &query.quality {
            url.query_pairs_mut().append_pair("quality", quality);
        }
        let bytes = self.fetch(url, query.lang, deadline).await?;
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if response["status"] != "ok" {
            return Err(invalid());
        }
        let data = &response["data"];
        if data["movie_count"].as_u64() == Some(0) {
            return Ok(Vec::new());
        }
        let rows = data["movies"].as_array().ok_or_else(invalid)?;
        let mut ids = HashSet::new();
        Ok(rows
            .iter()
            .filter_map(|row| movie(row, query))
            .filter(|film| ids.insert(film.id.clone()))
            .take(query.limit())
            .collect())
    }
}

fn movie(row: &Value, query: &Search) -> Option<Resource> {
    let id = row["id"].as_u64()?.to_string();
    let title = match query.lang {
        Lang::En => text(&row["title_english"], 300).or_else(|| text(&row["title"], 300)),
        Lang::Zh => text(&row["title"], 300).or_else(|| text(&row["title_english"], 300)),
    }
    .or_else(|| text(&row["title_long"], 300))?;
    let mut hashes = HashSet::new();
    let variants: Vec<_> = row["torrents"]
        .as_array()?
        .iter()
        .filter_map(|torrent| {
            let quality = text(&torrent["quality"], 32);
            let codec = text(&torrent["video_codec"], 32);
            let matches = match query.quality.as_deref() {
                None => true,
                Some("1080p.x265") => {
                    quality.as_deref() == Some("1080p.x265")
                        || (quality.as_deref() == Some("1080p")
                            && codec
                                .as_deref()
                                .is_some_and(|c| c.eq_ignore_ascii_case("x265")))
                }
                Some(q) => quality
                    .as_deref()
                    .is_some_and(|v| v.eq_ignore_ascii_case(q)),
            };
            if !matches {
                return None;
            }
            let hash = magnet::info_hash(torrent["hash"].as_str()?)?;
            if !hashes.insert(hash.clone()) {
                return None;
            }
            Some(Variant {
                magnet: magnet::uri(&hash, &title),
                quality,
                codec,
                size: text(&torrent["size"], 32),
                seeds: torrent["seeds"].as_u64(),
                peers: torrent["peers"].as_u64(),
            })
        })
        .take(32)
        .collect();
    if variants.is_empty() {
        return None;
    }
    Some(Resource {
        id,
        title,
        provider: "YTS",
        variants,
        metadata: Metadata::Movie {
            year: row["year"].as_u64().filter(|n| (1800..=9999).contains(n)),
            language: text(&row["language"], 64),
            imdb_id: text(&row["imdb_code"], 32),
            rating: row["rating"].as_f64().filter(|n| (0.0..=10.0).contains(n)),
        },
    })
}
