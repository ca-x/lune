//! Minimal HLS parsing for whole-episode caching. Only finished VOD playlists are accepted.
use super::Error;
use axum::http::StatusCode;
use std::collections::HashMap;
use url::Url;

pub(super) type Result<T> = std::result::Result<T, Error>;

#[derive(Clone)]
pub(super) struct Asset {
    pub(super) url: Url,
    pub(super) name: String,
    pub(super) kind: AssetKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AssetKind {
    Segment,
    Map,
    Key,
}

#[derive(Clone)]
pub(super) struct Playlist {
    /// Manifest with every URL replaced by a relative cache asset name.
    pub(super) manifest: String,
    pub(super) assets: Vec<Asset>,
}

fn format() -> Error {
    Error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "cache_format".into())
}

fn live() -> Error {
    Error(StatusCode::CONFLICT, "cache_live".into())
}

fn too_large() -> Error {
    Error(StatusCode::PAYLOAD_TOO_LARGE, "cache_large".into())
}

pub(super) fn media_url(value: &str, base: &Url) -> Result<Url> {
    let url = base.join(value).map_err(|_| format())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || value.contains("{$")
    {
        return Err(format());
    }
    Ok(url)
}

/// Return the lowest-bandwidth variant for a master playlist, or parse a media playlist.
pub(super) enum Parsed {
    Variant(Url),
    Media(Playlist),
}

pub(super) fn parse(text: &str, base: &Url) -> Result<Parsed> {
    let text = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    if lines.first() != Some(&"#EXTM3U") || lines.len() > 50_000 {
        return Err(format());
    }
    let external: Vec<&str> = lines
        .iter()
        .filter(|line| line.starts_with("#EXT-X-MEDIA:") && line.contains("URI=\""))
        .filter_map(|line| group_id(line))
        .collect();
    let mut variants: Vec<(u64, Url)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !line.starts_with("#EXT-X-STREAM-INF:") {
            continue;
        }
        let uses_external = ["AUDIO=", "VIDEO="]
            .iter()
            .any(|field| attribute(line, field).is_some_and(|group| external.contains(&group)));
        if uses_external {
            continue;
        }
        let Some(next) = lines.get(index + 1) else {
            return Err(format());
        };
        if next.is_empty() || next.starts_with('#') {
            return Err(format());
        }
        let bandwidth = attribute(line, "BANDWIDTH=")
            .and_then(|value| value.parse().ok())
            .unwrap_or(u64::MAX);
        variants.push((bandwidth, media_url(next, base)?));
    }
    if !variants.is_empty() {
        variants.sort_by_key(|(bandwidth, _)| *bandwidth);
        return Ok(Parsed::Variant(variants.swap_remove(0).1));
    }
    if lines
        .iter()
        .any(|line| line.starts_with("#EXT-X-STREAM-INF:"))
    {
        return Err(Error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "cache_tracks".into(),
        ));
    }
    if !lines.contains(&"#EXT-X-ENDLIST") {
        return Err(live());
    }

    let mut files: Vec<Asset> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();

    let fragmented = lines.iter().any(|line| line.starts_with("#EXT-X-MAP:"));
    let mut segments = 0usize;
    let mut manifest = String::with_capacity(text.len());
    for line in &lines {
        if line.is_empty() || *line == "#EXTM3U" {
            manifest.push_str(line);
            manifest.push('\n');
            continue;
        }
        if !line.starts_with('#') {
            let position = local(
                &mut files,
                &mut index,
                base,
                line,
                if fragmented { "m4s" } else { "ts" },
                AssetKind::Segment,
            )?;
            let asset = files[position].clone();
            manifest.push_str(&asset.name);
            manifest.push('\n');
            segments += 1;
            continue;
        }
        if line.starts_with("#EXT-X-KEY:") || line.starts_with("#EXT-X-MAP:") {
            let key = line.starts_with("#EXT-X-KEY:");
            if key && *line == "#EXT-X-KEY:METHOD=NONE" {
                manifest.push_str(line);
                manifest.push('\n');
                continue;
            }
            if key {
                let method = attribute(line, "METHOD=");
                if method != Some("AES-128") {
                    return Err(Error(
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "cache_protected".into(),
                    ));
                }
                if let Some(format) = attribute(line, "KEYFORMAT=")
                    && format != "identity"
                {
                    return Err(Error(
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "cache_protected".into(),
                    ));
                }
            }
            let uri = attribute(line, "URI=").ok_or_else(format)?;
            if line.matches("URI=").count() != 1 {
                return Err(format());
            }
            let position = local(
                &mut files,
                &mut index,
                base,
                uri,
                if key { "key" } else { "mp4" },
                if key { AssetKind::Key } else { AssetKind::Map },
            )?;
            let asset = files[position].clone();
            manifest.push_str(&line.replacen(uri, &asset.name, 1));
            manifest.push('\n');
            continue;
        }
        if line.contains("URI=")
            || [
                "#EXT-X-DEFINE",
                "#EXT-X-PART",
                "#EXT-X-PRELOAD-HINT",
                "#EXT-X-SKIP",
                "#EXT-X-GAP",
                "#EXT-X-I-FRAMES-ONLY",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        {
            return Err(format());
        }
        let keep = [
            "#EXTINF",
            "#EXT-X-VERSION",
            "#EXT-X-TARGETDURATION",
            "#EXT-X-MEDIA-SEQUENCE",
            "#EXT-X-DISCONTINUITY",
            "#EXT-X-DISCONTINUITY-SEQUENCE",
            "#EXT-X-ENDLIST",
            "#EXT-X-PLAYLIST-TYPE",
            "#EXT-X-INDEPENDENT-SEGMENTS",
            "#EXT-X-BYTERANGE",
            "#EXT-X-PROGRAM-DATE-TIME",
            "#EXT-X-START",
            "#EXT-X-BITRATE",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix));
        if keep {
            manifest.push_str(line);
            manifest.push('\n');
        }
    }
    if segments == 0 || !lines.iter().any(|line| line.starts_with("#EXTINF:")) {
        return Err(format());
    }
    Ok(Parsed::Media(Playlist {
        manifest,
        assets: files,
    }))
}

fn attribute<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.find(key)? + key.len();
    let rest = &line[start..];
    let end = rest.find([',', '"']).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

fn local(
    files: &mut Vec<Asset>,
    index: &mut HashMap<String, usize>,
    base: &Url,
    path: &str,
    fallback: &str,
    kind: AssetKind,
) -> Result<usize> {
    let url = media_url(path, base)?;
    let key = url.to_string();
    if let Some(existing) = index.get(&key) {
        return Ok(*existing);
    }
    if files.len() >= 8192 {
        return Err(too_large());
    }
    let extension = url
        .path()
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "ts" | "aac" | "mp3" | "mp4" | "m4s" | "m4a" | "m4v" | "ac3" | "vtt" | "key"
            )
        })
        .unwrap_or(fallback)
        .to_ascii_lowercase();
    let name = format!("{}.{}", files.len() + 1, extension);
    index.insert(key, files.len());
    files.push(Asset { url, name, kind });
    Ok(files.len() - 1)
}

fn group_id(line: &str) -> Option<&str> {
    attribute(line, "GROUP-ID=")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example/a/index.m3u8").unwrap()
    }

    #[test]
    fn master_playlist_selects_the_lowest_bandwidth_variant() {
        let raw = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000\nhi.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=200000\nlo.m3u8\n";
        match parse(raw, &base()).unwrap() {
            Parsed::Variant(url) => assert_eq!(url.as_str(), "https://cdn.example/a/lo.m3u8"),
            _ => panic!("expected variant"),
        }
    }

    #[test]
    fn finished_media_playlist_rewrites_every_url() {
        let raw = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\nseg1.ts\n#EXTINF:4,\nseg2.ts\n#EXT-X-ENDLIST\n";
        let Parsed::Media(playlist) = parse(raw, &base()).unwrap() else {
            panic!("expected media");
        };
        assert_eq!(playlist.assets.len(), 2);
        assert!(playlist.manifest.contains("1.ts"));
        assert!(!playlist.manifest.contains("seg1.ts"));
    }

    #[test]
    fn live_and_encrypted_playlists_are_rejected() {
        assert_eq!(
            parse("#EXTM3U\n#EXTINF:4,\nseg.ts\n", &base())
                .err()
                .map(|error| error.1),
            Some("cache_live".into())
        );
        let encrypted =
            "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"k\"\n#EXTINF:4,\nseg.ts\n#EXT-X-ENDLIST\n";
        assert_eq!(
            parse(encrypted, &base()).err().map(|error| error.1),
            Some("cache_protected".into())
        );
    }
}
