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
const MAX_HTML_BYTES: usize = 1024 * 1024;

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
    fetch_page_with_links(client, raw_url, query.unwrap_or(""), d).await
}

async fn try_configured_provider(
    client: &reqwest::Client,
    config: &Config,
    provider: &str,
    query: &str,
    limit: usize,
) -> Option<Vec<SearchHit>> {
    let resolved = if provider == "auto" {
        resolve_auto_provider(config)
    } else {
        Some(provider)
    };
    match resolved? {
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
        "exa" => {
            let key = config.resolve_search_api_key()?;
            let body = serde_json::json!({
                "query": query,
                "numResults": limit,
                "contents": { "text": { "maxCharacters": 400 } }
            });
            let resp = client
                .post("https://api.exa.ai/search")
                .header("x-api-key", key)
                .header("Content-Type", "application/json")
                .json(&body)
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let text = resp.text().await.ok()?;
            parse_exa_json(&text, limit)
        }
        _ => None,
    }
}

fn resolve_auto_provider(config: &Config) -> Option<&'static str> {
    if config.searxng_url.is_some() {
        return Some("searxng");
    }
    if std::env::var("TAVILY_API_KEY").is_ok() {
        return Some("tavily");
    }
    if std::env::var("BRAVE_API_KEY").is_ok() {
        return Some("brave");
    }
    if std::env::var("EXA_API_KEY").is_ok() {
        return Some("exa");
    }
    None
}

async fn search_public_sources(
    client: &reqwest::Client,
    query: &str,
    limit: usize,
) -> Vec<SearchHit> {
    let has_cyrillic = has_cyrillic(query);
    let kw = extract_search_keywords(query);
    let latin = extract_latin_keywords(query);
    let core_q = if kw.is_empty() { query } else { kw.as_str() };
    let wiki_host = if has_cyrillic && latin.is_empty() {
        "ru.wikipedia.org"
    } else {
        "en.wikipedia.org"
    };
    let wiki_query = if has_cyrillic && !latin.is_empty() {
        latin.as_str()
    } else {
        core_q
    };
    let github_query = if has_cyrillic && !latin.is_empty() {
        latin.as_str()
    } else {
        core_q
    };
    let arch_term = archwiki_term(core_q);

    let q_enc = url_encode(core_q);
    let wiki_enc = url_encode(wiki_query);
    let ru_wiki_enc = url_encode(core_q);
    let gh_enc = url_encode(github_query);
    let arch_enc = url_encode(&arch_term);
    let per_se = (limit / 3).max(2);

    let (
        ddg_res,
        wiki_res,
        ru_wiki_res,
        arch_res,
        man_res,
        unix_res,
        ubuntu_res,
        so_res,
        super_res,
        gh_repo_res,
        gh_issue_res,
        hn_res,
        crates_res,
    ) = tokio::join!(
        fetch_duckduckgo(client, &q_enc),
        fetch_wikipedia(client, wiki_host, &wiki_enc, limit / 2),
        async {
            if has_cyrillic {
                fetch_wikipedia(client, "ru.wikipedia.org", &ru_wiki_enc, 2).await
            } else {
                Vec::new()
            }
        },
        fetch_archwiki(client, &arch_enc, 5, has_cyrillic),
        fetch_man_archlinux(client, &q_enc, 3),
        fetch_stackexchange(client, core_q, "unix", per_se),
        fetch_stackexchange(client, core_q, "askubuntu", per_se),
        fetch_stackexchange(client, core_q, "stackoverflow", per_se),
        fetch_stackexchange(client, core_q, "superuser", per_se),
        fetch_github_repos(client, &gh_enc, (limit / 3).max(2)),
        fetch_github_issues(client, &gh_enc, (limit / 3).max(2)),
        fetch_hn_algolia(client, &q_enc, 3),
        fetch_crates_io(client, &gh_enc, 3),
    );

    let mut all = Vec::new();
    if has_cyrillic {
        all.extend(ru_wiki_res);
    }
    all.extend(ddg_res);
    all.extend(wiki_res);
    all.extend(arch_res);
    all.extend(man_res);
    all.extend(unix_res);
    all.extend(ubuntu_res);
    all.extend(so_res);
    all.extend(super_res);
    all.extend(gh_repo_res);
    all.extend(gh_issue_res);
    all.extend(hn_res);
    if all.len() < limit {
        all.extend(crates_res);
    }
    all
}

fn has_cyrillic(s: &str) -> bool {
    s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c))
}

pub(crate) fn extract_search_keywords(query: &str) -> String {
    const STOP: &[&str] = &[
        "how",
        "to",
        "the",
        "what",
        "is",
        "are",
        "was",
        "were",
        "in",
        "on",
        "for",
        "of",
        "a",
        "an",
        "with",
        "from",
        "by",
        "at",
        "be",
        "do",
        "does",
        "can",
        "should",
        "my",
        "me",
        "please",
        "find",
        "search",
        "about",
        "this",
        "that",
        "it",
        "and",
        "or",
        "using",
        "fix",
        "solve",
        "как",
        "что",
        "такое",
        "где",
        "почему",
        "зачем",
        "для",
        "на",
        "в",
        "по",
        "с",
        "и",
        "или",
        "это",
        "этот",
        "эта",
        "мой",
        "моя",
        "мне",
        "нужно",
        "можно",
        "пожалуйста",
        "почини",
        "починить",
        "найди",
        "найти",
        "исправь",
        "исправить",
        "объясни",
        "работ",
        "работает",
        "сделать",
        "делать",
        "ошибка",
        "ошибку",
        "ошибки",
    ];
    let kept: Vec<&str> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .filter(|w| {
            let low = w.to_lowercase();
            !STOP.contains(&low.as_str())
        })
        .collect();
    if kept.is_empty() {
        query.trim().to_string()
    } else {
        kept.join(" ")
    }
}

pub(crate) fn extract_latin_keywords(query: &str) -> String {
    let cleaned = extract_search_keywords(query);
    let latin: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|w| {
            w.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                && w.chars().any(|c| c.is_ascii_alphanumeric())
        })
        .collect();
    if latin.is_empty() {
        return String::new();
    }
    latin.join(" ")
}

fn archwiki_term(core: &str) -> String {
    let words: Vec<&str> = core
        .split_whitespace()
        .filter(|w| {
            !matches!(
                w.to_lowercase().as_str(),
                "permission" | "denied" | "error" | "failed" | "ubuntu" | "debian" | "linux"
            )
        })
        .take(5)
        .collect();
    if words.is_empty() {
        core.split_whitespace().next().unwrap_or(core).to_string()
    } else {
        words.join(" ")
    }
}

fn se_site_url(site: &str, qid: i64, link: &str) -> String {
    if !link.is_empty() {
        return link.to_string();
    }
    match site {
        "stackoverflow" => format!("https://stackoverflow.com/q/{qid}"),
        "askubuntu" => format!("https://askubuntu.com/q/{qid}"),
        "superuser" => format!("https://superuser.com/q/{qid}"),
        other => format!("https://{other}.stackexchange.com/q/{qid}"),
    }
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
    if limit == 0 {
        return Vec::new();
    }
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

async fn fetch_archwiki(
    client: &reqwest::Client,
    encoded_q: &str,
    limit: usize,
    allow_cyrillic: bool,
) -> Vec<SearchHit> {
    let text_url = format!(
        "https://wiki.archlinux.org/api.php?action=query&list=search&srsearch={encoded_q}&srwhat=text&format=json&srlimit=10"
    );
    let mut hits = if let Ok(body) = http_get(client, &text_url).await {
        parse_archwiki_search_json(&body, limit, allow_cyrillic)
    } else {
        Vec::new()
    };
    if hits.is_empty() {
        let title_url = format!(
            "https://wiki.archlinux.org/api.php?action=query&list=search&srsearch={encoded_q}&srwhat=title&format=json&srlimit=10"
        );
        if let Ok(body) = http_get(client, &title_url).await {
            hits = parse_archwiki_search_json(&body, limit, allow_cyrillic);
        }
    }
    hits
}

fn parse_archwiki_search_json(body: &str, limit: usize, allow_cyrillic: bool) -> Vec<SearchHit> {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(items) = val.pointer("/query/search").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(title) = item.get("title").and_then(Value::as_str) else {
            continue;
        };
        if is_foreign_archwiki_title(title, allow_cyrillic) {
            continue;
        }
        let raw_snip = item.get("snippet").and_then(Value::as_str).unwrap_or("");
        let snippet = raw_snip
            .replace("<span class=\"searchmatch\">", "")
            .replace("</span>", "");
        let trimmed = snippet.trim();
        if trimmed.starts_with("#REDIRECT") {
            continue;
        }
        let page_url = format!(
            "https://wiki.archlinux.org/title/{}",
            title.replace(' ', "_")
        );
        out.push(SearchHit {
            title: title.to_string(),
            url: page_url,
            snippet: clip(trimmed, 260),
            source: "archwiki".to_string(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn is_foreign_archwiki_title(title: &str, allow_cyrillic: bool) -> bool {
    let Some(paren) = title.find(" (") else {
        return false;
    };
    if !title.ends_with(')') {
        return false;
    }
    if allow_cyrillic && title[paren..].starts_with(" (Русский)") {
        return false;
    }
    true
}

async fn fetch_man_archlinux(
    client: &reqwest::Client,
    encoded_q: &str,
    limit: usize,
) -> Vec<SearchHit> {
    let url = format!("https://man.archlinux.org/search?q={encoded_q}");
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    parse_man_archlinux_html(&body, limit)
}

fn parse_man_archlinux_html(html: &str, limit: usize) -> Vec<SearchHit> {
    let mut out: Vec<SearchHit> = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = html;
    while let Some(idx) = rest.find("href=\"/man/") {
        rest = &rest[idx + 6..];
        let Some(end_q) = rest.find('"') else {
            break;
        };
        let path = &rest[..end_q];
        if !path.ends_with(".en") {
            continue;
        }
        let after = &rest[end_q + 1..];
        let Some(gt) = after.find('>') else {
            continue;
        };
        let after_gt = &after[gt + 1..];
        let Some(close) = after_gt.find("</a>") else {
            continue;
        };
        let label = decode_entities(after_gt[..close].trim());
        if label.is_empty() {
            continue;
        }
        let full_url = format!("https://man.archlinux.org{path}");
        if !seen.insert(full_url.clone()) {
            continue;
        }
        let source = path
            .trim_start_matches("/man/")
            .split('/')
            .take(2)
            .collect::<Vec<_>>()
            .join("/");
        out.push(SearchHit {
            title: label,
            url: full_url,
            snippet: format!("Linux man page ({source})"),
            source: "archman".to_string(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

async fn fetch_stackexchange(
    client: &reqwest::Client,
    query: &str,
    site: &str,
    limit: usize,
) -> Vec<SearchHit> {
    if limit == 0 || query.trim().is_empty() {
        return Vec::new();
    }
    let hits = fetch_stackexchange_once(client, query, site, limit).await;
    if !hits.is_empty() {
        return hits;
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.len() > 2 {
        let short = words[..2].join(" ");
        return fetch_stackexchange_once(client, &short, site, limit).await;
    }
    hits
}

async fn fetch_stackexchange_once(
    client: &reqwest::Client,
    query: &str,
    site: &str,
    limit: usize,
) -> Vec<SearchHit> {
    let encoded = url_encode(query);
    let url = format!(
        "https://api.stackexchange.com/2.3/search/advanced?order=desc&sort=relevance&q={encoded}&site={site}&pagesize={limit}"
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
            let link = item.get("link").and_then(Value::as_str).unwrap_or("");
            let score = item.get("score").and_then(Value::as_i64).unwrap_or(0);
            let answered = item
                .get("is_answered")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let tags: Vec<&str> = item
                .get("tags")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).take(3).collect())
                .unwrap_or_default();
            let status = if answered { "answered" } else { "unanswered" };
            let tag_part = if tags.is_empty() {
                String::new()
            } else {
                format!(", tags: {}", tags.join(", "))
            };
            Some(SearchHit {
                title: title.to_string(),
                url: se_site_url(site, qid, link),
                snippet: clip(&format!("[{status}, score {score}{tag_part}]"), 240),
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
    if limit == 0 || encoded_q.is_empty() {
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
                format!("{desc} (stars {stars})")
            } else {
                format!("{desc} [{lang}, stars {stars}]")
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
    if limit == 0 || encoded_q.is_empty() {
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

async fn fetch_hn_algolia(
    client: &reqwest::Client,
    encoded_q: &str,
    limit: usize,
) -> Vec<SearchHit> {
    if limit == 0 || encoded_q.is_empty() {
        return Vec::new();
    }
    let url = format!(
        "https://hn.algolia.com/api/v1/search?query={encoded_q}&tags=story&hitsPerPage={limit}"
    );
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(hits) = val.get("hits").and_then(Value::as_array) else {
        return Vec::new();
    };
    hits.iter()
        .take(limit)
        .filter_map(|h| {
            let title = h
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| h.get("story_title").and_then(Value::as_str))?;
            let url = h
                .get("url")
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    h.get("objectID")
                        .and_then(Value::as_str)
                        .map(|id| format!("https://news.ycombinator.com/item?id={id}"))
                })?;
            let points = h.get("points").and_then(Value::as_i64).unwrap_or(0);
            let comments = h.get("num_comments").and_then(Value::as_i64).unwrap_or(0);
            Some(SearchHit {
                title: title.to_string(),
                url,
                snippet: format!("[HN, {points} pts, {comments} comments]"),
                source: "hn".to_string(),
            })
        })
        .collect()
}

async fn fetch_crates_io(
    client: &reqwest::Client,
    encoded_q: &str,
    limit: usize,
) -> Vec<SearchHit> {
    if limit == 0 || encoded_q.is_empty() {
        return Vec::new();
    }
    let url = format!("https://crates.io/api/v1/crates?q={encoded_q}&per_page={limit}");
    let Ok(body) = http_get(client, &url).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Vec::new();
    };
    let Some(crates) = val.get("crates").and_then(Value::as_array) else {
        return Vec::new();
    };
    crates
        .iter()
        .take(limit)
        .filter_map(|c| {
            let name = c.get("name").and_then(Value::as_str)?;
            let version = c
                .get("newest_version")
                .and_then(Value::as_str)
                .unwrap_or("");
            let desc = c.get("description").and_then(Value::as_str).unwrap_or("");
            let url = c
                .get("repository")
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("https://crates.io/crates/{name}"));
            Some(SearchHit {
                title: format!("{name} v{version}"),
                url,
                snippet: clip(desc, 240),
                source: "crates.io".to_string(),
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

fn parse_exa_json(body: &str, limit: usize) -> Option<Vec<SearchHit>> {
    let val = serde_json::from_str::<Value>(body).ok()?;
    let results = val.get("results").and_then(Value::as_array)?;
    Some(
        results
            .iter()
            .take(limit)
            .filter_map(|r| {
                let title = r.get("title").and_then(Value::as_str)?;
                let url = r.get("url").and_then(Value::as_str)?;
                let content = r
                    .get("text")
                    .or_else(|| r.get("summary"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                Some(SearchHit {
                    title: title.to_string(),
                    url: url.to_string(),
                    snippet: clip(content.trim(), 280),
                    source: "exa".to_string(),
                })
            })
            .collect(),
    )
}

fn dedup_and_rank(hits: &mut Vec<SearchHit>, query: &str) {
    let keywords: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| w.to_lowercase())
        .collect();

    let mut seen = HashSet::new();
    hits.retain(|h| !h.url.is_empty() && seen.insert(h.url.clone()));

    hits.sort_by_key(|h| std::cmp::Reverse(score_hit(h, &keywords)));
}

fn score_hit(hit: &SearchHit, keywords: &[String]) -> i32 {
    let title_low = hit.title.to_lowercase();
    let hay = format!("{} {} {}", hit.title, hit.snippet, hit.url).to_lowercase();
    let mut score = 0;
    for kw in keywords {
        if title_low.contains(kw) {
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
    Ok(extracted.text.chars().take(12_000).collect())
}

pub fn validate_public_url(url: &Url) -> Result<()> {
    match url.scheme() {
        "http" | "https" => {}
        other => anyhow::bail!("unsupported URL scheme '{other}'"),
    }
    let Some(host) = url.host_str() else {
        anyhow::bail!("URL has no host");
    };
    let host_lower = host.to_lowercase();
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
        if let Some(end) = after.to_lowercase().find("</title>") {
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
    let lower = cleaned.to_lowercase();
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
        let lower = rest.to_lowercase();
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

fn is_block_tag(tag: &str) -> bool {
    let name = tag
        .trim_start_matches('/')
        .split(|c: char| c.is_whitespace() || c == '/')
        .next()
        .unwrap_or("");
    matches!(
        name,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "tr"
            | "br"
            | "hr"
            | "pre"
            | "blockquote"
            | "section"
            | "article"
            | "header"
            | "main"
            | "dt"
            | "dd"
            | "table"
            | "ul"
            | "ol"
    )
}

fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(16_000));
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut last_ws = true;

    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' => {
                if in_tag {
                    in_tag = false;
                    if is_block_tag(&tag_buf) {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                        last_ws = true;
                    } else if !out.ends_with(' ') && !out.ends_with('\n') {
                        out.push(' ');
                    }
                }
            }
            _ if in_tag => {
                if tag_buf.len() < 24 {
                    tag_buf.push(ch);
                }
            }
            '\n' | '\r' | '\t' | ' ' => {
                if !last_ws {
                    out.push(' ');
                    last_ws = true;
                }
            }
            c => {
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
    if joined.chars().count() > 80_000 {
        joined.chars().take(80_000).collect()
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
        .filter(|w| w.chars().count() >= 3)
        .map(|w| w.to_lowercase())
        .collect();
    let mut scored: Vec<(i32, String)> = links
        .iter()
        .filter(|u| u.as_str() != base.as_str())
        .map(|u| {
            let low = u.to_lowercase();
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
            page.text.contains("Inline TUI\nRatatui builds"),
            "block tags should preserve newlines: {:?}",
            page.text
        );
        assert!(
            page.links
                .contains(&"https://example.org/docs/next.html".to_string())
        );
        assert!(
            page.links
                .contains(&"https://github.com/ratatui/ratatui".to_string())
        );
    }

    #[test]
    fn html_to_text_splits_paragraphs_into_distinct_lines() {
        let html = "<div><h2>Fix Docker</h2><p>Run usermod -aG docker $USER.</p><ul><li>Logout</li><li>Re-login</li></ul></div>";
        let text = html_to_text(html);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() >= 4, "expected split lines, got {text:?}");
        assert_eq!(lines[0], "Fix Docker");
        assert!(lines.iter().any(|l| l.contains("usermod")));
    }

    #[test]
    fn extracts_core_keywords_and_latin_fallback() {
        assert_eq!(
            extract_search_keywords("how to fix docker permission denied on ubuntu"),
            "docker permission denied ubuntu"
        );
        assert_eq!(
            extract_latin_keywords("как починить docker permission denied"),
            "docker permission denied"
        );
    }

    #[test]
    fn formats_stackexchange_links_and_parses_exa_json() {
        assert_eq!(
            se_site_url("unix", 42, ""),
            "https://unix.stackexchange.com/q/42"
        );
        assert_eq!(se_site_url("askubuntu", 7, ""), "https://askubuntu.com/q/7");
        assert_eq!(
            se_site_url("unix", 42, "https://unix.stackexchange.com/q/42/x"),
            "https://unix.stackexchange.com/q/42/x"
        );

        let exa_json = r#"{"results":[{"title":"Ratatui","url":"https://ratatui.rs","text":"Rust TUI library"}]}"#;
        let hits = parse_exa_json(exa_json, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Ratatui");
        assert_eq!(hits[0].source, "exa");
    }

    #[test]
    fn dedup_and_rank_handles_cyrillic_case_insensitively() {
        let mut hits = vec![
            SearchHit {
                title: "Служба systemd".to_string(),
                url: "https://wiki.archlinux.org/title/Systemd".to_string(),
                snippet: "Описание Systemd таймеров".to_string(),
                source: "archwiki".to_string(),
            },
            SearchHit {
                title: "Unrelated".to_string(),
                url: "https://example.org/other".to_string(),
                snippet: "nothing".to_string(),
                source: "web".to_string(),
            },
        ];
        dedup_and_rank(&mut hits, "Systemd");
        assert_eq!(hits[0].url, "https://wiki.archlinux.org/title/Systemd");
    }

    #[test]
    fn parses_archwiki_search_filters_translations_and_redirects() {
        let raw = r##"{"query":{"search":[
            {"title":"Systemd (Español)","snippet":"<span class=\"searchmatch\">systemd</span>"},
            {"title":"Netfilter","snippet":"#REDIRECT [[Nftables]]"},
            {"title":"Systemd/Sandboxing","snippet":"Harden <span class=\"searchmatch\">services</span>"},
            {"title":"Systemd (Русский)","snippet":"Описание"}
        ]}}"##;
        let en = parse_archwiki_search_json(raw, 5, false);
        assert_eq!(en.len(), 1);
        assert_eq!(en[0].title, "Systemd/Sandboxing");
        assert!(en[0].snippet.contains("Harden services"));
        assert!(!en[0].snippet.contains("<span"));

        let ru = parse_archwiki_search_json(raw, 5, true);
        assert_eq!(ru.len(), 2);
        assert_eq!(ru[0].title, "Systemd/Sandboxing");
        assert_eq!(ru[1].title, "Systemd (Русский)");
    }

    #[test]
    fn parses_man_archlinux_english_links() {
        let html = r#"
            <a href="/man/core/systemd/systemd.exec.5.en">systemd.exec(5)</a>
            <a href="/man/extra/man-pages-de/systemd.exec.5.de">systemd.exec(5)</a>
            <a href="/man/core/systemd/systemd.exec.5.en">systemd.exec(5)</a>
            <a href="/man/core/systemd/systemd.timer.5.en">systemd.timer(5)</a>
        "#;
        let hits = parse_man_archlinux_html(html, 3);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "systemd.exec(5)");
        assert_eq!(
            hits[0].url,
            "https://man.archlinux.org/man/core/systemd/systemd.exec.5.en"
        );
        assert_eq!(hits[1].title, "systemd.timer(5)");
    }

    #[tokio::test]
    #[ignore]
    async fn live_web_search_smoke() {
        let client = crate::llm::create_http_client().unwrap();
        let cfg = Config::default();

        let en = web_search(
            &client,
            &cfg,
            "how to fix docker permission denied ubuntu",
            false,
            6,
        )
        .await
        .unwrap();
        assert!(
            en.hits.len() >= 3,
            "expected >=3 hits for EN query, got {}",
            en.hits.len()
        );

        let ru = web_search(&client, &cfg, "как работает systemd timer", false, 6)
            .await
            .unwrap();
        assert!(
            ru.hits.len() >= 3,
            "expected >=3 hits for RU mixed query, got {}",
            ru.hits.len()
        );
    }
}
