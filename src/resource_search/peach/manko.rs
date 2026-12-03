use serde::Deserialize;
use serde_json::Value;

use super::{
    Error, Instant, MAX_DETAILS, MagnetResults, Provider, ResourceSearch, Search, Variant,
    collect_details, invalid, magnet, magnet_resource, provider_url, work_id,
};
use crate::resource_search::text;

// The basE91 alphabet used on the search and detail wire responses.
const ALPHABET: &[u8; 91] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#$%&()*+,./:;<=>?@[]^_`{|}~\"";

#[derive(Deserialize)]
struct Envelope {
    data: Value,
    success: Option<bool>,
}

fn decode_base91(encoded: &str) -> Result<Vec<u8>, Error> {
    let mut digits = [None; 256];
    for (value, &symbol) in ALPHABET.iter().enumerate() {
        digits[usize::from(symbol)] = Some(value as u32);
    }
    let mut decoded = Vec::with_capacity(encoded.len());
    let mut symbols = encoded.bytes();
    let (mut reservoir, mut bits) = (0, 0);
    while let Some(symbol) = symbols.next() {
        let low = digits[usize::from(symbol)].ok_or_else(invalid)?;
        let Some(symbol) = symbols.next() else {
            decoded.push((reservoir | (low << bits)) as u8);
            break;
        };
        let high = digits[usize::from(symbol)].ok_or_else(invalid)?;
        let pair = low + 91 * high;
        reservoir |= pair << bits;
        bits += if pair & 8191 > 88 { 13 } else { 14 };
        while bits >= 8 {
            decoded.push(reservoir as u8);
            reservoir >>= 8;
            bits -= 8;
        }
    }
    Ok(decoded)
}

fn data(body: &[u8]) -> Result<Value, Error> {
    let response: Envelope = serde_json::from_slice(body).map_err(|_| invalid())?;
    if response.success == Some(false) {
        return Err(invalid());
    }
    match response.data {
        Value::String(encoded) => {
            serde_json::from_slice(&decode_base91(&encoded)?).map_err(|_| invalid())
        }
        value => Ok(value),
    }
}

fn count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

fn parse_detail(body: &[u8], id: &str, title: &str) -> MagnetResults {
    let detail = data(body)?;
    if detail["_id"].as_str() != Some(id) {
        return Err(invalid());
    }

    let mut rows = Vec::new();
    let mut partial = false;
    for (link, size) in [
        (&detail["torrent_url_2"], &detail["file_size_2"]),
        (&detail["torrent_url_1"], &detail["file_size_1"]),
    ] {
        if link.is_null() || link.as_str().is_some_and(str::is_empty) {
            continue;
        }
        let Some(hash) = link
            .as_str()
            .or_else(|| link["url"].as_str())
            .and_then(|uri| magnet::hash_from_uri(uri.trim()))
        else {
            partial = true;
            continue;
        };

        let size = text(size, 32).or_else(|| {
            let bytes = count(&link["size_bytes"])?;
            (bytes > 0).then(|| format!("{:.1} MiB", bytes as f64 / 1048576.0))
        });
        let variant = Variant {
            size,
            quality: text(&link["quality"], 32),
            seeds: count(&link["seeds"]),
            peers: count(&link["peers"]),
            ..Variant::default()
        };
        let title = text(&link["name"], 300).unwrap_or_else(|| title.to_owned());
        rows.push(magnet_resource(Provider::Manko, hash, title, variant));
    }
    if rows.is_empty() && partial {
        return Err(invalid());
    }
    Ok((rows, partial))
}

pub(in crate::resource_search) async fn search(
    service: &ResourceSearch,
    search: &Search,
    deadline: Instant,
) -> MagnetResults {
    let base = &service.peach.manko;
    let mut url = provider_url(base, "swx/searchBy")?;
    url.query_pairs_mut().extend_pairs([
        ("keyword", search.q.trim()),
        ("by", "title"),
        ("page", "1"),
        ("size", "20"),
    ]);
    let body = service.fetch(url, search.lang, deadline).await?;
    let data = data(&body)?;
    let rows = data.as_array().ok_or_else(invalid)?;
    let mut seen = std::collections::HashSet::new();
    let works: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let id = row["_id"].as_str()?;
            let title = text(&row["title"], 300)?;
            (work_id(id) && seen.insert(id)).then(|| (id.to_owned(), title))
        })
        .take(MAX_DETAILS + 1)
        .collect();
    if works.is_empty() && !rows.is_empty() {
        return Err(invalid());
    }
    collect_details(works, search.limit(), |(id, title)| async move {
        let url = provider_url(base, &format!("swx/movie/detail/{id}"))?;
        let body = service.fetch(url, search.lang, deadline).await?;
        parse_detail(&body, &id, &title)
    })
    .await
}
