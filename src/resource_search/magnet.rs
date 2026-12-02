use super::*;
use futures_util::{StreamExt, stream};
use regex::Regex;
use std::sync::LazyLock;

// Extract only the provider's alphanumeric detail IDs. Generate each request path locally.
static DETAIL_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<a\b[^>]*?\shref\s*=\s*["']/magnet/([a-z0-9]{1,64})["']"#)
        .expect("detail link pattern")
});
static TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<h1\b[^>]*>(.*?)</h1\s*>").expect("heading pattern"));
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").expect("inline tag pattern"));
static SIZE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<dt>\s*(?:文件大小|檔案大小|file size)\s*[:：]?\s*</dt>\s*<dd>([^<]*)</dd>")
        .expect("file size pattern")
});
static INPUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<input\b[^>]*?\sid\s*=\s*["']input-magnet["'][^>]*>"#)
        .expect("magnet input pattern")
});
static VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\svalue\s*=\s*["']([^"']*)["']"#).expect("input value pattern")
});

pub(super) fn info_hash(hash: &str) -> Option<String> {
    if !(hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit())
        || hash.len() == 32
            && hash
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || (b'2'..=b'7').contains(&b)))
    {
        return None;
    }
    let parsed = librqbit::Magnet::parse(&format!(
        "magnet:?xt=urn:btih:{}",
        hash.to_ascii_uppercase()
    ))
    .ok()?;
    parsed.as_id20().map(|id| id.as_string())
}

pub(super) fn hash_from_uri(raw: &str) -> Option<String> {
    if raw.len() > 8192 {
        return None;
    }
    let magnet = Url::parse(raw).ok()?;
    if magnet.scheme() != "magnet"
        || !magnet.path().is_empty()
        || magnet.has_authority()
        || magnet.fragment().is_some()
    {
        return None;
    }
    let mut hashes = magnet.query_pairs().filter_map(|(key, value)| {
        if key != "xt" {
            return None;
        }
        value
            .to_ascii_lowercase()
            .strip_prefix("urn:btih:")
            .and_then(info_hash)
    });
    let hash = hashes.next()?;
    hashes.next().is_none().then_some(hash)
}

pub(super) fn uri(hash: &str, title: &str) -> String {
    let mut magnet =
        Url::parse(&format!("magnet:?xt=urn:btih:{hash}")).expect("validated info hash");
    magnet
        .query_pairs_mut()
        .append_pair("dn", title)
        .append_pair("tr", "udp://tracker.opentrackr.org:1337/announce");
    magnet.into()
}

fn detail_ids(html: &str, limit: usize) -> Result<Vec<String>, Error> {
    let mut seen = HashSet::new();
    let ids: Vec<_> = DETAIL_LINK
        .captures_iter(html)
        .filter_map(|cap| Some(cap.get(1)?.as_str()))
        .filter(|id| seen.insert(*id))
        .take(limit)
        .map(str::to_owned)
        .collect();
    if ids.is_empty() && !html.contains("我们未能找到关于") && !html.contains("No results found")
    {
        return Err(invalid());
    }
    Ok(ids)
}

fn plain_text(value: &str, max: usize) -> Option<String> {
    let stripped = TAG.replace_all(value, "");
    let decoded = html_escape::decode_html_entities(&stripped);
    let value = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    (!value.is_empty() && !value.chars().any(char::is_control))
        .then(|| value.chars().take(max).collect())
}

fn detail(id: &str, html: &str) -> Option<Resource> {
    let title = plain_text(TITLE.captures(html)?.get(1)?.as_str(), 300)?;
    let input = INPUT.find(html)?.as_str();
    let raw = VALUE.captures(input)?.get(1)?.as_str();
    if raw.len() > 16384 {
        return None;
    }
    let once = html_escape::decode_html_entities(raw);
    let raw = html_escape::decode_html_entities(&once);
    let hash = hash_from_uri(&raw)?;
    let size = SIZE
        .captures(html)
        .and_then(|cap| plain_text(cap.get(1)?.as_str(), 32));
    let variant = Variant {
        magnet: uri(&hash, &title),
        size,
        ..Default::default()
    };
    Some(Resource {
        id: id.into(),
        title,
        provider: "Cilisousuo",
        variants: vec![variant],
        metadata: Metadata::Magnet { sources: vec![] },
    })
}

impl ResourceSearch {
    pub(super) async fn cilisousuo(
        &self,
        query: &Search,
        deadline: Instant,
    ) -> Result<(Vec<Resource>, bool), Error> {
        let mut url = provider_url(&self.magnets, "search")?;
        url.query_pairs_mut().append_pair("q", query.q.trim());
        let bytes = self.fetch(url, query.lang, deadline).await?;
        let ids = detail_ids(
            std::str::from_utf8(&bytes).map_err(|_| invalid())?,
            query.limit(),
        )?;
        let mut pending = stream::iter(ids.into_iter().enumerate())
            .map(|(index, id)| async move {
                let url = provider_url(&self.magnets, &format!("magnet/{id}"))?;
                let body = self.fetch(url, query.lang, deadline).await?;
                let item = detail(&id, std::str::from_utf8(&body).map_err(|_| invalid())?)
                    .ok_or_else(invalid)?;
                Ok::<_, Error>((index, item))
            })
            .buffer_unordered(3);
        let mut found = Vec::new();
        let mut failure = None;
        while let Some(result) = pending.next().await {
            match result {
                Ok(row) => found.push(row),
                Err(error) if failure.is_none() || error.0 == StatusCode::GATEWAY_TIMEOUT => {
                    failure = Some(error)
                }
                Err(_) => (),
            }
        }
        let partial = failure.is_some();
        if found.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        found.sort_unstable_by_key(|(index, _)| *index);
        Ok((found.into_iter().map(|(_, item)| item).collect(), partial))
    }
}
