use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

impl ResourceSearch {
    pub(super) async fn music(
        &self,
        query: &Search,
        deadline: Instant,
    ) -> Result<Vec<Resource>, Error> {
        let mut url = provider_url(&self.music, "search_type")?;
        url.query_pairs_mut()
            .append_pair("country", "hk")
            .append_pair(
                "lang",
                match query.lang {
                    Lang::En => "en",
                    Lang::Zh => "zh_TW",
                },
            )
            .append_pair("key", query.q.trim())
            .append_pair("type", "1");
        let bytes = self.fetch(url, query.lang, deadline).await?;
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if response.get("error_code").is_some_and(|v| v != 0) {
            return Err(invalid());
        }
        let albums = response["albums"].as_array().ok_or_else(invalid)?;
        let mut ids = HashSet::new();
        Ok(albums
            .iter()
            .filter_map(album)
            .filter(|item| ids.insert(item.id.clone()))
            .take(query.limit())
            .collect())
    }
}

fn album(row: &Value) -> Option<Resource> {
    let id = row["id"].as_str()?;
    // JOOX uses opaque base64-like IDs. Its public album pages always live on www.joox.com.
    if !(1..=128).contains(&id.len())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_+=".contains(&b))
    {
        return None;
    }
    let title = text(&row["name"], 300)?;
    let artist = row["artist_list"]
        .as_array()
        .map(|artists| {
            artists
                .iter()
                .filter_map(|a| artist_name(a["name"].as_str()?))
                .take(8)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    Some(Resource {
        id: id.to_owned(),
        title,
        provider: "JOOX",
        variants: Vec::new(),
        metadata: Metadata::Music {
            artist,
            release_date: text(&row["publish_date"], 32),
            track_count: row["track_count"].as_u64(),
            official_url: format!("https://www.joox.com/hk/album/{id}"),
        },
    })
}

fn artist_name(name: &str) -> Option<String> {
    // The public API mixes plain text with standard base64-encoded UTF-8 artist names.
    let decoded = STANDARD
        .decode(name)
        .ok()
        .and_then(|b| String::from_utf8(b).ok());
    let name = decoded
        .as_deref()
        .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        .unwrap_or(name)
        .trim();
    (!name.is_empty() && !name.chars().any(char::is_control))
        .then(|| name.chars().take(300).collect())
}
