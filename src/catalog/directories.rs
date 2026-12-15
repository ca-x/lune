//! Search a user-selected public MacCMS directory. Never execute page scripts
//! or send a LUNE user's cloud credentials to a directory.
use super::*;
use scraper::{Html, Selector};

static DETAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^/(?:index\.php/)?(?:voddetail/|detail/|vod/detail/id/)[0-9]{1,18}(?:\.html?)?/?$")
        .unwrap()
});
static SHARE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://(?:pan\.quark\.cn|drive\.uc\.cn|pan\.baidu\.com)/s/[a-zA-Z0-9_-]+(?:\?pwd=[a-zA-Z0-9]{4,8})?"#).unwrap()
});

fn results(base: &Url, html: &str, adult: bool) -> Vec<Value> {
    let page = Html::parse_document(html);
    let anchors = Selector::parse("a[href]").unwrap();
    let images = Selector::parse("img").unwrap();
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for anchor in page.select(&anchors) {
        let Ok(link) = base.join(anchor.attr("href").unwrap_or_default()) else {
            continue;
        };
        if link.origin() != base.origin()
            || !DETAIL.is_match(link.path())
            || seen.contains(link.path())
        {
            continue;
        }
        // Poster cards often contain a status badge such as "全36集".
        // Use their image description or wait for the separate title anchor.
        let image = anchor.select(&images).next();
        let label = if let Some(image) = image {
            image.attr("alt").unwrap_or_default().to_owned()
        } else {
            anchor.text().collect::<String>()
        };
        let title = anchor
            .attr("title")
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&label)
            .trim();
        if title.is_empty()
            || title.len() > 400
            || matches!(title, "下载" | "详情" | "播放" | "立即播放")
            || (!adult && adult_category(title))
        {
            continue;
        }
        seen.insert(link.path().to_owned());
        rows.push(json!({"path":link.path(),"title":title}));
        if rows.len() == 50 {
            break;
        }
    }
    rows
}

fn shares(html: &str) -> Vec<String> {
    let plain = html
        .replace("\\/", "/")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/");
    let mut seen = HashSet::new();
    SHARE
        .find_iter(&plain)
        .map(|m| m.as_str().replacen("http://", "https://", 1))
        .filter(|s| s.len() <= 512 && seen.insert(s.clone()))
        .take(300)
        .collect()
}

async fn page(state: &AppState, target: Url) -> Result<String> {
    let (endpoint, response) = state
        .catalog
        .relay
        .document(None, "", target.clone())
        .await?;
    if endpoint.origin() != target.origin() || !response.status().is_success() {
        return Err(UPSTREAM);
    }
    let bytes = crate::config::read_subscription_payload(response)
        .await
        .map_err(|_| UPSTREAM)?;
    Ok(decode_text(&bytes).into_owned())
}

pub(super) async fn browse(
    State(state): State<AppState>,
    cfg: Sources,
    Query(params): Query<Params>,
) -> Result<Json<Value>> {
    if cfg.child.is_some() {
        return Err(Failure(StatusCode::FORBIDDEN, "无权访问网盘目录"));
    }
    let config = state.config().await.map_err(|_| UPSTREAM)?;
    let access = SourceAccess::new(&config, &cfg.username);
    let sites: Vec<_> = Source::load(&config, &["pan_sites"], "api")
        .into_iter()
        .filter(|s| {
            !s.disabled
                && access.permits(&s.key, s.adult || adult_category(&s.name))
                && Url::parse(&s.address).is_ok_and(|u| relay::public_http(&u))
        })
        .collect();
    let Some(key) = params.get("source") else {
        return Ok(Json(
            json!({"sites":sites.iter().map(|s|json!({"key":s.key,"name":s.name})).collect::<Vec<_>>()}),
        ));
    };
    let site = sites
        .iter()
        .find(|s| s.key == *key)
        .ok_or(Failure(StatusCode::NOT_FOUND, "网盘目录不可用"))?;
    let base = url(&site.address)?;
    let adult = access.permits_adult();
    tokio::time::timeout(Duration::from_secs(12), async {
        if let Some(path) = params.get("path") {
            if !DETAIL.is_match(path) {
                return Err(Failure(StatusCode::BAD_REQUEST, "无效详情地址"));
            }
            let html = page(&state, base.join(path).map_err(|_| UPSTREAM)?).await?;
            let links = tokio::task::spawn_blocking(move || shares(&html))
                .await
                .map_err(|_| UPSTREAM)?;
            return Ok(Json(json!({"links":links})));
        }
        let query = field(&params, "q")?.trim();
        if query.len() > 400 || (!adult && adult_category(query)) {
            return Err(Failure(StatusCode::BAD_REQUEST, "无效搜索词"));
        }
        let mut loaded = false;
        for route in [
            "/index.php/vod/search.html",
            "/vodsearch/-------------.html",
        ] {
            let mut target = base.join(route).map_err(|_| UPSTREAM)?;
            target.query_pairs_mut().append_pair("wd", query);
            let Ok(html) = page(&state, target).await else {
                continue;
            };
            loaded = true;
            let origin = base.clone();
            let rows = tokio::task::spawn_blocking(move || results(&origin, &html, adult))
                .await
                .map_err(|_| UPSTREAM)?;
            if !rows.is_empty() {
                return Ok(Json(json!({"rows":rows})));
            }
        }
        if loaded {
            Ok(Json(json!({"rows":[]})))
        } else {
            Err(UPSTREAM)
        }
    })
    .await
    .map_err(|_| Failure(StatusCode::GATEWAY_TIMEOUT, "网盘目录超时"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_local_detail_routes_and_known_share_hosts_are_accepted() {
        let base = Url::parse("https://site.test").unwrap();
        let rows = results(
            &base,
            r#"<a href="/index.php/vod/detail/id/805.html"><div>全36集</div><img alt="第二季"></a>
        <a href="/index.php/vod/detail/id/805.html"><strong>第二季</strong></a>
        <a href="/index.php/vod/detail/id/805.html">重复</a><a href="https://other.test/detail/5">其他</a>
        <a href="/admin">无效</a>"#,
            false,
        );
        assert_eq!(
            rows,
            vec![json!({"title":"第二季","path":"/index.php/vod/detail/id/805.html"})]
        );
        assert!(!DETAIL.is_match("//evil.test/voddetail/1.html"));
        assert!(!DETAIL.is_match("/detail/1/../../admin"));
        assert_eq!(
            shares(
                r#"https:\/\/pan.quark.cn\/s\/demo https://pan.quark.cn/s/demo https://pan.baidu.com/s/token?pwd=abcd https://drive.uc.cn/s/x https://pan.baidu.com.evil.org/s/id"#
            ),
            [
                "https://pan.quark.cn/s/demo",
                "https://pan.baidu.com/s/token?pwd=abcd",
                "https://drive.uc.cn/s/x"
            ]
        );
    }
}
