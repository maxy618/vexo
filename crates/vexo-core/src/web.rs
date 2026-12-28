use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;
use url::Url;

use crate::config::Config;

const UA: &str = concat!(
    "vexo/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/maxy618/vexo)"
);
const MAX_HTML_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct WebSearchOutcome {
    pub hits: Vec<SearchHit>,
    pub corpus: String,
}

pub async fn web_search(
    client: &reqwest::Client,
    config: &Config,
    query: &str,
    deep: bool,
    limit: usize,
) -> Result<WebSearchOutcome> {
    let q = query.trim();
    if q.is_empty() {
        anyhow::bail!("web_search query cannot be empty");
    }
    let max_hits = limit.clamp(3, 12);

    let mut hits = Vec::new();
    let provider = config
        .search_provider
        .as_deref()
        .unwrap_or("auto")
        .to_ascii_lowercase();

    if let Some(configured) = try_configured_provider(client, config, &provider, q, max_hits).await
        && !configured.is_empty()
    {
        hits = configured;
    }

    if hits.is_empty() {
        hits = search_public_sources(client, q, max_hits).await;
    }

    dedup_and_rank(&mut hits, q);
    hits.truncate(max_hits);

    let mut corpus = String::new();
    corpus.push_str(&format!("Web search: {q} ({} hits)\n", hits.len()));
    for (i, h) in hits.iter().enumerate() {
        corpus.push_str(&format!(
            "{}. [{}] {} - {}\n   {}\n",
            i + 1,
            h.source,
            h.title,
            h.url,
            h.snippet
        ));
    }

    if deep && !hits.is_empty() {
        let to_fetch: Vec<&SearchHit> = hits.iter().take(2).collect();
        let mut futs = Vec::new();
        for h in &to_fetch {
            futs.push(fetch_page_clean(client, &h.url, q, 1));
        }
        let results = futures_util::future::join_all(futs).await;
        for (h, res) in to_fetch.iter().zip(results) {
            if let Ok(text) = res {
                corpus.push_str(&format!(
                    "\n=== PAGE: {} ({}) ===\n{}\n",
                    h.title, h.url, text
                ));
            }
        }
    }

    Ok(WebSearchOutcome { hits, corpus })
}

pub async fn web_fetch(
    client: &reqwest::Client,
    raw_url: &str,
    query: Option<&str>,
    depth: usize,
) -> Result<String> {
    let d = depth.clamp(1, 2);
    let base = fetch_page_with_links(client, raw_url, query.unwrap_or(""), d).await?;
    Ok(base)
}

async fn try_configured_provider(
    client: &reqwest::Client,
    config: &Config,
    provider: &str,
    query: &str,
    limit: usize,
) -> Option<Vec<SearchHit>> {
    match provider {
        "searxng" => {
            let base = config.searxng_url.as_deref()?.trim_end_matches('/');
            let url = format!("{base}/search?q={}&format=json", url_encode(query));
            let resp = http_get(client, &url).await.ok()?;
            parse_searxng_json(&resp, limit)
        }
        "tavily" => {
            let key = config.resolve_search_api_key()?;
            let body = serde_json::json!({
                "api_key": key,
                "query": query,
                "max_results": limit,
            });
            let resp = client
                .post("https://api.tavily.com/search")
                .json(&body)
                .timeout(Duration::from_secs(8))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let text = resp.text().await.ok()?;
            parse_tavily_json(&text, limit)
        }
        "brave" => {
            let key = config.resolve_search_api_key()?;
            let url = format!(
                "https://api.search.brave.com/res/v1/web/search?q={}&count={limit}",
                url_encode(query)
            );
            let resp = client
                .get(&url)
                .header("X-Subscription-Token", key)
                .header("Accept", "application/json")
                .timeout(Duration::from_secs(8))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let text = resp.text().await.ok()?;
            parse_brave_json(&text, limit)
        }
        _ => None,
    }
}

async fn search_public_sources(
    client: &reqwest::Client,
    query: &str,
    limit: usize,
) -> Vec<SearchHit> {
    let has_cyrillic = query
        .chars()
        .any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    let wiki_host = if has_cyrillic {
        "ru.wikipedia.org"
    } else {
        "en.wikipedia.org"
    };
    let q = url_encode(query);
    let so_q = url_encode(query);

    let (ddg_res, wiki_res, arch_res, unix_res, so_res, gh_repo_res, gh_issue_res) = tokio::join!(
        fetch_duckduckgo(client, &q),
        fetch_wikipedia(client, wiki_host, &q, limit),
        fetch_archwiki(client, &q, limit),
        fetch_stackexchange(client, &so_q, "unix", limit / 2),
        fetch_stackexchange(client, &so_q, "stackoverflow", limit / 2),
        fetch_github_repos(client, &q, limit / 2),
        fetch_github_issues(client, &q, limit / 2),
    );

    let mut all = Vec::new();
    all.extend(ddg_res);
    all.extend(wiki_res);
    all.extend(arch_res);
    all.extend(unix_res);
    all.extend(so_res);
    all.extend(gh_repo_res);
    all.extend(gh_issue_res);
    all
}

async fn fetch_duckduckgo(client: &reqwest::Client, encoded_q: &str) -> Vec<SearchHit> {
    let url =
        format!("https://api.duckduckgo.com/?q={encoded_q}&format=json&no_html=1&skip_disambig=1");
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(abs) = val.get("AbstractText").and_then(Value::as_str)
        && !abs.trim().is_empty()
    {
        let heading = val
            .get("Heading")
            .and_then(Value::as_str)
            .unwrap_or("DuckDuckGo Abstract");
        let url = val
            .get("AbstractURL")
            .and_then(Value::as_str)
            .unwrap_or("https://duckduckgo.com");
        out.push(SearchHit {
            title: heading.to_string(),
            url: url.to_string(),
            snippet: clip(abs.trim(), 360),
            source: "ddg".to_string(),
        });
    }
    if let Some(topics) = val.get("RelatedTopics").and_then(Value::as_array) {
        for t in topics.iter().take(4) {
            if let (Some(text), Some(first_url)) = (
                t.get("Text").and_then(Value::as_str),
                t.get("FirstURL").and_then(Value::as_str),
            ) {
                out.push(SearchHit {
                    title: clip(text.lines().next().unwrap_or("Result"), 80),
                    url: first_url.to_string(),
                    snippet: clip(text, 240),
                    source: "ddg".to_string(),
                });
            }
        }
    }
    out
}

async fn fetch_wikipedia(
    client: &reqwest::Client,
    host: &str,
    encoded_q: &str,
    limit: usize,
) -> Vec<SearchHit> {
    let url = format!(
        "https://{host}/w/api.php?action=query&list=search&srsearch={encoded_q}&format=json&srlimit={limit}"
    );
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(items) = val.pointer("/query/search").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let title = item.get("title").and_then(Value::as_str)?;
            let snippet = item
                .get("snippet")
                .and_then(Value::as_str)
                .unwrap_or("")
                .replace("<span class=\"searchmatch\">", "")
                .replace("</span>", "");
            let page_url = format!("https://{host}/wiki/{}", title.replace(' ', "_"));
            Some(SearchHit {
                title: title.to_string(),
                url: page_url,
                snippet: clip(snippet.trim(), 260),
                source: "wiki".to_string(),
            })
        })
        .collect()
}

async fn fetch_archwiki(client: &reqwest::Client, encoded_q: &str, limit: usize) -> Vec<SearchHit> {
    let url = format!(
        "https://wiki.archlinux.org/api.php?action=opensearch&search={encoded_q}&limit={limit}&format=json"
    );
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let titles = arr.get(1).and_then(Value::as_array);
    let descs = arr.get(2).and_then(Value::as_array);
    let urls = arr.get(3).and_then(Value::as_array);
    let (Some(titles), Some(urls)) = (titles, urls) else {
        return Vec::new();
    };
    titles
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let title = t.as_str()?;
            let u = urls.get(i).and_then(Value::as_str).unwrap_or("");
            let desc = descs
                .and_then(|d| d.get(i))
                .and_then(Value::as_str)
                .unwrap_or("");
            Some(SearchHit {
                title: title.to_string(),
                url: u.to_string(),
                snippet: clip(desc, 240),
                source: "archwiki".to_string(),
            })
        })
        .collect()
}

async fn fetch_stackexchange(
    client: &reqwest::Client,
    encoded_q: &str,
    site: &str,
    limit: usize,
) -> Vec<SearchHit> {
    if limit == 0 {
        return Vec::new();
    }
    let url = format!(
        "https://api.stackexchange.com/2.3/search/excerpts?order=desc&sort=relevance&q={encoded_q}&site={site}&pagesize={limit}"
    );
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(items) = val.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let title = item.get("title").and_then(Value::as_str)?;
            let qid = item.get("question_id").and_then(Value::as_i64)?;
            let excerpt = item
                .get("excerpt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .replace("<span class=\"highlight\">", "")
                .replace("</span>", "");
            Some(SearchHit {
                title: title.to_string(),
                url: format!("https://{site}.stackexchange.com/q/{qid}"),
                snippet: clip(excerpt.trim(), 260),
                source: format!("se/{site}"),
            })
        })
        .collect()
}

async fn fetch_github_repos(
    client: &reqwest::Client,
    encoded_q: &str,
    limit: usize,
) -> Vec<SearchHit> {
    if limit == 0 {
        return Vec::new();
    }
    let url = format!("https://api.github.com/search/repositories?q={encoded_q}&per_page={limit}");
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(items) = val.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let full_name = item.get("full_name").and_then(Value::as_str)?;
            let html_url = item.get("html_url").and_then(Value::as_str)?;
            let desc = item
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let stars = item
                .get("stargazers_count")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let lang = item.get("language").and_then(Value::as_str).unwrap_or("");
            let snippet = if lang.is_empty() {
                format!("{desc} (★{stars})")
            } else {
                format!("{desc} [{lang}, ★{stars}]")
            };
            Some(SearchHit {
                title: full_name.to_string(),
                url: html_url.to_string(),
                snippet: clip(snippet.trim(), 240),
                source: "github".to_string(),
            })
        })
        .collect()
}

async fn fetch_github_issues(
    client: &reqwest::Client,
    encoded_q: &str,
    limit: usize,
) -> Vec<SearchHit> {
    if limit == 0 {
        return Vec::new();
    }
    let url = format!("https://api.github.com/search/issues?q={encoded_q}&per_page={limit}");
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(items) = val.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let title = item.get("title").and_then(Value::as_str)?;
            let html_url = item.get("html_url").and_then(Value::as_str)?;
            let body_snip = item.get("body").and_then(Value::as_str).unwrap_or("");
            let state = item.get("state").and_then(Value::as_str).unwrap_or("open");
            Some(SearchHit {
                title: title.to_string(),
                url: html_url.to_string(),
                snippet: clip(&format!("[{state}] {}", body_snip.replace('\n', " ")), 240),
                source: "gh-issues".to_string(),
            })
        })
        .collect()
}

fn parse_searxng_json(body: &str, limit: usize) -> Option<Vec<SearchHit>> {
    let val = serde_json::from_str::<Value>(body).ok()?;
    let results = val.get("results").and_then(Value::as_array)?;
    Some(
        results
            .iter()
            .take(limit)
            .filter_map(|r| {
                let title = r.get("title").and_then(Value::as_str)?;
                let url = r.get("url").and_then(Value::as_str)?;
                let content = r.get("content").and_then(Value::as_str).unwrap_or("");
                Some(SearchHit {
                    title: title.to_string(),
                    url: url.to_string(),
                    snippet: clip(content, 260),
                    source: "searxng".to_string(),
                })
            })
            .collect(),
    )
}

fn parse_tavily_json(body: &str, limit: usize) -> Option<Vec<SearchHit>> {
    let val = serde_json::from_str::<Value>(body).ok()?;
    let results = val.get("results").and_then(Value::as_array)?;
    Some(
        results
            .iter()
            .take(limit)
            .filter_map(|r| {
                let title = r.get("title").and_then(Value::as_str)?;
                let url = r.get("url").and_then(Value::as_str)?;
                let content = r.get("content").and_then(Value::as_str).unwrap_or("");
                Some(SearchHit {
                    title: title.to_string(),
                    url: url.to_string(),
                    snippet: clip(content, 280),
                    source: "tavily".to_string(),
                })
            })
            .collect(),
    )
}

fn parse_brave_json(body: &str, limit: usize) -> Option<Vec<SearchHit>> {
    let val = serde_json::from_str::<Value>(body).ok()?;
    let results = val.pointer("/web/results").and_then(Value::as_array)?;
    Some(
        results
            .iter()
            .take(limit)
            .filter_map(|r| {
                let title = r.get("title").and_then(Value::as_str)?;
                let url = r.get("url").and_then(Value::as_str)?;
                let desc = r.get("description").and_then(Value::as_str).unwrap_or("");
                Some(SearchHit {
                    title: title.to_string(),
                    url: url.to_string(),
                    snippet: clip(desc, 260),
                    source: "brave".to_string(),
                })
            })
            .collect(),
    )
}

fn dedup_and_rank(hits: &mut Vec<SearchHit>, query: &str) {
    let keywords: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(|w| w.to_ascii_lowercase())
        .collect();

    let mut seen = HashSet::new();
    hits.retain(|h| !h.url.is_empty() && seen.insert(h.url.clone()));

    hits.sort_by_key(|h| std::cmp::Reverse(score_hit(h, &keywords)));
}

fn score_hit(hit: &SearchHit, keywords: &[String]) -> i32 {
    let hay = format!("{} {} {}", hit.title, hit.snippet, hit.url).to_ascii_lowercase();
    let mut score = 0;
    for kw in keywords {
        if hit.title.to_ascii_lowercase().contains(kw) {
            score += 4;
        } else if hay.contains(kw) {
            score += 1;
        }
    }
    if !hit.snippet.is_empty() {
        score += 1;
    }
    score
}

pub async fn fetch_page_clean(
    client: &reqwest::Client,
    raw_url: &str,
    query: &str,
    depth: usize,
) -> Result<String> {
    fetch_page_with_links(client, raw_url, query, depth).await
}

async fn fetch_page_with_links(
    client: &reqwest::Client,
    raw_url: &str,
    query: &str,
    depth: usize,
) -> Result<String> {
    let parsed = Url::parse(raw_url).with_context(|| format!("invalid URL: {raw_url}"))?;
    validate_public_url(&parsed)?;

    let resp = client
        .get(parsed.clone())
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .with_context(|| format!("failed to fetch {raw_url}"))?;

    if !resp.status().is_success() {
        anyhow::bail!("fetch {raw_url} returned HTTP {}", resp.status().as_u16());
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_HTML_BYTES {
        anyhow::bail!("page {raw_url} exceeds 512 KB limit");
    }
    let raw = String::from_utf8_lossy(&bytes);

    let extracted =
        if content_type.contains("html") || raw.contains("<html") || raw.contains("<body") {
            extract_readable_html(&raw, &parsed)
        } else {
            ExtractedPage {
                title: parsed.as_str().to_string(),
                text: raw.chars().take(12_000).collect(),
                links: Vec::new(),
            }
        };

    let mut out = format!(
        "URL: {}\nTitle: {}\n\n{}",
        parsed,
        extracted.title,
        extracted.text.trim()
    );

    if depth >= 2 && !extracted.links.is_empty() {
        let mut ranked_links = rank_links(&extracted.links, query, &parsed);
        ranked_links.truncate(2);
        let mut futs = Vec::new();
        for link in &ranked_links {
            futs.push(fetch_subpage_text(client, link));
        }
        let sub_results = futures_util::future::join_all(futs).await;
        for (link, res) in ranked_links.iter().zip(sub_results) {
            if let Ok(text) = res {
                out.push_str(&format!("\n\n=== Linked page: {link} ===\n{text}"));
            }
        }
    }

    Ok(out)
}

async fn fetch_subpage_text(client: &reqwest::Client, url_str: &str) -> Result<String> {
    let parsed = Url::parse(url_str)?;
    validate_public_url(&parsed)?;
    let resp = client
        .get(parsed.clone())
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(7))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("subpage returned {}", resp.status().as_u16());
    }
    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_HTML_BYTES {
        anyhow::bail!("subpage too large");
    }
    let raw = String::from_utf8_lossy(&bytes);
    let extracted = extract_readable_html(&raw, &parsed);
    Ok(extracted.text.chars().take(4_000).collect())
}

pub fn validate_public_url(url: &Url) -> Result<()> {
    match url.scheme() {
        "http" | "https" => {}
        other => anyhow::bail!("unsupported URL scheme '{other}'"),
    }
    let Some(host) = url.host_str() else {
        anyhow::bail!("URL has no host");
    };
    let host_lower = host.to_ascii_lowercase();
    if host_lower == "localhost"
        || host_lower.ends_with(".local")
        || host_lower == "::1"
        || host_lower == "[::1]"
    {
        anyhow::bail!("blocked private/local host: {host}");
    }
    if let Ok(ip) = host_lower.parse::<std::net::IpAddr>() {
        let forbidden = match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback() || v6.is_unique_local() || v6.is_unspecified()
            }
        };
        if forbidden {
            anyhow::bail!("blocked private/loopback IP: {ip}");
        }
    }
    Ok(())
}

struct ExtractedPage {
    title: String,
    text: String,
    links: Vec<String>,
}

fn extract_readable_html(html: &str, base: &Url) -> ExtractedPage {
    let mut title = String::new();
    if let Some(start) = html.find("<title")
        && let Some(gt) = html[start..].find('>')
    {
        let after = &html[start + gt + 1..];
        if let Some(end) = after.to_ascii_lowercase().find("</title>") {
            title = decode_entities(after[..end].trim());
        }
    }
    if title.is_empty() {
        title = base.as_str().to_string();
    }

    let mut cleaned = html.to_string();
    for tag in ["script", "style", "noscript", "svg", "nav", "footer"] {
        cleaned = strip_tag_block(&cleaned, tag);
    }

    let mut links = Vec::new();
    let lower = cleaned.to_ascii_lowercase();
    let bytes = cleaned.as_bytes();
    let mut i = 0;
    while i + 5 < bytes.len() {
        if bytes[i] == b'h'
            && (lower[i..].starts_with("href=\"") || lower[i..].starts_with("href='"))
        {
            let quote = bytes[i + 5];
            let start = i + 6;
            if let Some(rel_end) = bytes[start..].iter().position(|&b| b == quote) {
                let raw_href = &cleaned[start..start + rel_end];
                if let Ok(joined) = base.join(raw_href.trim())
                    && validate_public_url(&joined).is_ok()
                    && !links.contains(&joined.to_string())
                {
                    links.push(joined.to_string());
                }
                i = start + rel_end;
                continue;
            }
        }
        i += 1;
    }

    let text = html_to_text(&cleaned);
    ExtractedPage { title, text, links }
}

fn strip_tag_block(html: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(pos) = lower.find(&open) else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        if let Some(end_rel) = lower[pos..].find(&close) {
            rest = &rest[pos + end_rel + close.len()..];
        } else {
            break;
        }
    }
    out
}

fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(16_000));
    let mut in_tag = false;
    let mut last_ws = true;
    let mut newline_run = 0usize;

    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
            }
            '>' => {
                if in_tag {
                    in_tag = false;
                    if !out.ends_with(' ') && !out.ends_with('\n') {
                        out.push(' ');
                    }
                }
            }
            _ if in_tag => {}
            '\n' | '\r' | '\t' | ' ' => {
                if !last_ws {
                    out.push(' ');
                    last_ws = true;
                }
            }
            c => {
                if c == '\n' {
                    newline_run += 1;
                    if newline_run <= 2 {
                        out.push('\n');
                    }
                }
                out.push(c);
                last_ws = false;
            }
        }
    }

    let decoded = decode_entities(&out);
    let mut lines: Vec<String> = decoded
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    lines.dedup();
    let joined = lines.join("\n");
    if joined.chars().count() > 12_000 {
        joined.chars().take(12_000).collect()
    } else {
        joined
    }
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

fn rank_links(links: &[String], query: &str, base: &Url) -> Vec<String> {
    let kws: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let mut scored: Vec<(i32, String)> = links
        .iter()
        .filter(|u| u.as_str() != base.as_str())
        .map(|u| {
            let low = u.to_ascii_lowercase();
            let mut sc = 0;
            for kw in &kws {
                if low.contains(kw) {
                    sc += 4;
                }
            }
            if Url::parse(u)
                .ok()
                .and_then(|p| p.host_str().map(ToString::to_string))
                == base.host_str().map(ToString::to_string)
            {
                sc += 1;
            }
            (sc, u.clone())
        })
        .collect();
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    scored.into_iter().map(|(_, u)| u).collect()
}

async fn http_get(client: &reqwest::Client, url: &str) -> Result<String> {
    let resp = client
        .get(url)
        .header("User-Agent", UA)
        .timeout(Duration::from_secs(6))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("HTTP {}", resp.status().as_u16());
    }
    Ok(resp.text().await?)
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_ssrf_private_and_loopback_urls() {
        assert!(validate_public_url(&Url::parse("http://127.0.0.1:8080").unwrap()).is_err());
        assert!(
            validate_public_url(&Url::parse("http://169.254.169.254/latest/meta-data").unwrap())
                .is_err()
        );
        assert!(validate_public_url(&Url::parse("http://localhost/admin").unwrap()).is_err());
        assert!(validate_public_url(&Url::parse("file:///etc/passwd").unwrap()).is_err());
        assert!(
            validate_public_url(&Url::parse("https://docs.rs/ratatui/latest/ratatui/").unwrap())
                .is_ok()
        );
    }

    #[test]
    fn extracts_readable_text_and_links_from_html() {
        let base = Url::parse("https://example.org/docs/intro.html").unwrap();
        let html = r#"
            <html><head><title>Ratatui Guide</title><style>body{color:red}</style></head>
            <body><script>alert(1)</script><h1>Inline TUI</h1>
            <p>Ratatui builds terminal UIs in Rust &amp; beyond.</p>
            <a href="/docs/next.html">Next Chapter</a>
            <a href="https://github.com/ratatui/ratatui">GitHub</a></body></html>
        "#;
        let page = extract_readable_html(html, &base);
        assert_eq!(page.title, "Ratatui Guide");
        assert!(page.text.contains("Inline TUI"));
        assert!(page.text.contains("Rust & beyond"));
        assert!(!page.text.contains("alert(1)"));
        assert!(
            page.links
                .contains(&"https://example.org/docs/next.html".to_string())
        );
        assert!(
            page.links
                .contains(&"https://github.com/ratatui/ratatui".to_string())
        );
    }
}
