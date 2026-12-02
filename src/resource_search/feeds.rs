use super::*;
use futures_util::{StreamExt, stream};
use std::collections::HashMap;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Provider {
    Cilisousuo,
    Mikan,
    Nyaa,
    Acgrip,
    Dmhy,
}

impl Provider {
    const ALL: [Self; 5] = [
        Self::Cilisousuo,
        Self::Mikan,
        Self::Nyaa,
        Self::Acgrip,
        Self::Dmhy,
    ];

    fn feed(
        self,
        service: &ResourceSearch,
    ) -> Option<(&Option<Url>, &'static str, &'static str, &'static str)> {
        Some(match self {
            Self::Cilisousuo => return None,
            Self::Mikan => (&service.feeds[0], "RSS/Search", "searchstr", "Mikan"),
            Self::Nyaa => (&service.feeds[1], "", "q", "Nyaa"),
            Self::Acgrip => (&service.feeds[2], "page/1.xml", "term", "ACG.RIP"),
            Self::Dmhy => (&service.feeds[3], "topics/rss/rss.xml", "keyword", "DMHY"),
        })
    }
}

struct FeedItem {
    title: String,
    size: Option<String>,
    seeds: Option<u64>,
    peers: Option<u64>,
    hash: Option<String>,
    torrent: Option<Url>,
}

fn rss(body: &[u8], endpoint: &Url, limit: usize) -> Result<Vec<FeedItem>, Error> {
    let xml = std::str::from_utf8(body).map_err(|_| invalid())?;
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid())?;
    let channel = doc
        .root_element()
        .children()
        .find(|node| node.has_tag_name("channel"))
        .filter(|_| doc.root_element().has_tag_name("rss"))
        .ok_or_else(invalid)?;
    Ok(channel
        .children()
        .filter(|node| node.has_tag_name("item"))
        .filter_map(|item| {
            let field = |key| {
                item.children()
                    .find(|node| node.is_element() && node.tag_name().name() == key)
                    .and_then(|node| node.text())
                    .map(str::trim)
            };
            let title = field("title")?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if title.is_empty() {
                return None;
            }
            let enclosure = item.children().find(|node| node.has_tag_name("enclosure"));
            let links = [
                field("magnetURI"),
                enclosure.and_then(|node| node.attribute("url")),
                field("link"),
            ];
            let hash = field("infoHash")
                .and_then(magnet::info_hash)
                .or_else(|| links.into_iter().flatten().find_map(magnet::hash_from_uri));
            let torrent = links.into_iter().flatten().find_map(|raw| {
                let url = endpoint.join(raw).ok()?;
                (url.origin() == endpoint.origin()
                    && !url.authority().contains('@')
                    && url.fragment().is_none()
                    && (url.path().ends_with(".torrent")
                        || (enclosure.is_some_and(|e| {
                            e.attribute("url") == Some(raw)
                                && e.attribute("type") == Some("application/x-bittorrent")
                        }))))
                .then_some(url)
            });
            let size = field("size")
                .filter(|size| !size.is_empty() && !size.chars().any(char::is_control))
                .map(|size| size.chars().take(32).collect())
                .or_else(|| {
                    enclosure
                        .and_then(|node| node.attribute("length"))?
                        .parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)
                        .map(|n| format!("{:.1} MiB", n as f64 / 1048576.0))
                });
            Some(FeedItem {
                title: title.chars().take(300).collect(),
                size,
                hash,
                torrent,
                seeds: field("seeders").and_then(|value| value.parse().ok()),
                peers: field("leechers").and_then(|value| value.parse().ok()),
            })
        })
        .take(limit)
        .collect())
}

impl ResourceSearch {
    async fn feed(
        &self,
        provider: Provider,
        search: &Search,
        deadline: Instant,
    ) -> Result<(Vec<Resource>, bool), Error> {
        let Some((base, path, parameter, name)) = provider.feed(self) else {
            return self.cilisousuo(search, deadline).await;
        };
        let mut endpoint = provider_url(base, path)?;
        if provider == Provider::Nyaa {
            endpoint.query_pairs_mut().append_pair("page", "rss");
        }
        endpoint
            .query_pairs_mut()
            .append_pair(parameter, search.q.trim());
        let body = self.fetch(endpoint.clone(), search.lang, deadline).await?;
        let items = rss(&body, &endpoint, search.limit())?;
        let mut partial = false;
        let mut pending = stream::iter(items)
            .map(|item| async move {
                let hash = match item.hash {
                    Some(hash) => hash,
                    None => {
                        let url = item.torrent.ok_or_else(invalid)?;
                        let body = self.fetch(url, search.lang, deadline).await?;
                        librqbit::torrent_from_bytes(&body)
                            .map_err(|_| invalid())?
                            .info_hash
                            .as_string()
                    }
                };
                let variant = Variant {
                    magnet: magnet::uri(&hash, &item.title),
                    size: item.size,
                    seeds: item.seeds,
                    peers: item.peers,
                    ..Default::default()
                };
                Ok::<_, Error>(Resource {
                    id: hash,
                    title: item.title,
                    provider: name,
                    variants: vec![variant],
                    metadata: Metadata::Magnet { sources: vec![] },
                })
            })
            .buffered(4);
        let mut results = Vec::new();
        let mut failure = None;
        while let Some(item) = pending.next().await {
            match item {
                Ok(item) => results.push(item),
                Err(error) => {
                    partial = true;
                    failure = Some(error);
                }
            }
        }
        if results.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok((results, partial))
    }

    pub(super) async fn magnets(
        &self,
        search: &Search,
        deadline: Instant,
    ) -> Result<(Vec<Resource>, bool), Error> {
        let selected: Vec<_> = match search.provider {
            Some(provider) => vec![provider],
            None => Provider::ALL
                .into_iter()
                .filter(|provider| {
                    provider
                        .feed(self)
                        .map_or(self.magnets.is_some(), |(base, ..)| base.is_some())
                })
                .collect(),
        };
        let mut pending = stream::iter(selected)
            .map(|provider| self.feed(provider, search, deadline))
            .buffered(5);
        let (mut feeds, mut partial, mut failure) = (Vec::new(), false, None);
        while let Some(result) = pending.next().await {
            match result {
                Ok((rows, incomplete)) => {
                    feeds.push(rows.into_iter());
                    partial |= incomplete;
                }
                Err(error) => {
                    partial = true;
                    failure = Some(error);
                }
            }
        }
        if feeds.is_empty() {
            return Err(failure.unwrap_or(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Magnet sources unavailable".into(),
            )));
        }

        let mut indexed = HashMap::<String, usize>::new();
        let mut results: Vec<Resource> = Vec::new();
        loop {
            let mut more = false;
            for feed in &mut feeds {
                let Some(row) = feed.next() else {
                    continue;
                };
                more = true;
                let Some(hash) = magnet::hash_from_uri(&row.variants[0].magnet) else {
                    continue;
                };
                if let Some(&index) = indexed.get(&hash) {
                    let current = &mut results[index];
                    if let Metadata::Magnet { sources } = &mut current.metadata
                        && row.provider != current.provider
                        && !sources.contains(&row.provider)
                    {
                        sources.push(row.provider);
                    }
                    let variant = &mut current.variants[0];
                    if variant.seeds.is_none() {
                        variant.seeds = row.variants[0].seeds;
                        variant.peers = row.variants[0].peers;
                    }
                } else if results.len() < search.limit() {
                    indexed.insert(hash, results.len());
                    results.push(row);
                }
            }
            if !more {
                break;
            }
        }
        Ok((results, partial))
    }
}
