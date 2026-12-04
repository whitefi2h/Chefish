use crate::db::{ApiError, Result};
use reqwest::{blocking::Client, redirect::Policy, Url};
use scraper::{Html, Selector};
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

fn fail(message: &str) -> ApiError {
    ApiError {
        code: "SITE_SEARCH".into(),
        message: message.into(),
    }
}
pub fn search(query: &str) -> Result<Value> {
    crate::site_access::check()?;
    let mut url = Url::parse("https://www.xiachufang.com/search/").unwrap();
    url.query_pairs_mut()
        .append_pair("keyword", query)
        .append_pair("cat", "1001");
    let client = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .user_agent("Chefish/0.1 recipe-search")
        .build()
        .map_err(|_| fail("无法建立站内搜索连接"))?;
    let response = client
        .get(url)
        .send()
        .map_err(|_| fail("下厨房站内搜索暂时无法连接"))?;
    if crate::site_access::is_limited(response.status()) {
        return Err(crate::site_access::rate_limited(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()),
        ));
    }
    if response.status().is_redirection() || response.status()==reqwest::StatusCode::FORBIDDEN {return Err(crate::site_access::verification_required());}
    if !response.status().is_success() {
        return Err(fail("下厨房暂未提供站内搜索内容"));
    }
    if !response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase()
        .contains("text/html")
    {
        return Err(fail("站内搜索返回内容不是网页"));
    }
    let mut bytes = Vec::new();
    response
        .take(2_000_001)
        .read_to_end(&mut bytes)
        .map_err(|_| fail("站内搜索读取未完成"))?;
    if bytes.len() > 2_000_000 {
        return Err(fail("站内搜索页面过大"));
    }
    let html = String::from_utf8(bytes).map_err(|_| fail("站内搜索编码无法识别"))?;
    parse(&html)
}
pub fn search_western(source: &str, query: &str) -> Result<Value> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 80 {
        return Err(fail("请输入不超过 80 字的菜名"));
    }
    let source_url = match source {
        "goodfood" => "https://www.bbcgoodfood.com/search",
        "recipetineats" => "https://www.recipetineats.com/",
        "giallozafferano" => "https://www.giallozafferano.com/recipes-search/",
        _ => return Err(fail("不支持这个菜谱来源")),
    };
    let query = if query.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)) {
        let result = crate::ai::completion(
            "把用户给出的菜名翻成简洁英文菜谱搜索词。仅返回 JSON {query:string}。不添加解释，保留主要食材。",
            json!({"text":query}),
        ).map_err(|_| fail("中文关键词需要模型转换，请配置模型，或直接输入英文菜名"))?;
        result["query"].as_str().filter(|s| !s.trim().is_empty() && s.chars().count() <= 80)
            .ok_or_else(|| fail("未能生成搜索词，请试试英文菜名"))?.trim().to_owned()
    } else {
        query.to_owned()
    };
    let mut url = Url::parse(source_url).unwrap();
    match source {
        "goodfood" => { url.query_pairs_mut().append_pair("q", &query); }
        "recipetineats" => { url.query_pairs_mut().append_pair("s", &query); }
        _ => { url.path_segments_mut().unwrap().pop_if_empty().push(&query.replace(' ', "+")).push(""); }
    }
    let client = Client::builder().redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8)).timeout(Duration::from_secs(20))
        .user_agent("Chefish/0.1 recipe-import").build()
        .map_err(|_| fail("无法建立站内搜索连接"))?;
    let response = client.get(url.clone()).send()
        .map_err(|_| fail("菜谱网站暂时无法连接"))?;
    if !response.status().is_success() {
        return Err(fail("菜谱网站暂未提供搜索结果，请稍后重试或粘贴菜谱链接"));
    }
    let mut bytes = Vec::new();
    response.take(2_000_001).read_to_end(&mut bytes)
        .map_err(|_| fail("搜索页面读取未完成"))?;
    if bytes.len() > 2_000_000 { return Err(fail("搜索页面过大")); }
    let html = String::from_utf8(bytes).map_err(|_| fail("搜索页面编码无法识别"))?;
    Ok(parse_western(&html, &url, source))
}

fn parse_western(html: &str, base: &Url, source: &str) -> Value {
    let root = Html::parse_document(html);
    let links = Selector::parse(match source {
        "goodfood" => ".search-result--list .card__content a[href]",
        "giallozafferano" => "article .gz-title a[href]",
        _ => "main .entry-title-link[href]",
    }).unwrap();
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for link in root.select(&links) {
        let Ok(candidate) = base.join(link.value().attr("href").unwrap()) else { continue; };
        if candidate.host_str() != base.host_str() { continue; }
        let Ok(url) = crate::recipe_import::canonical_url(candidate.as_str()) else { continue; };
        let title = link.text().collect::<Vec<_>>().join(" ");
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 160 || !seen.insert(url.clone()) { continue; }
        rows.push(json!({"id":url,"url":url,"title":title,"snippet":"","rating":null,"madeCount":null,"author":null,"source":source}));
        if rows.len() == 50 { break; }
    }
    json!(rows)
}

pub(crate) fn parse(html: &str) -> Result<Value> {
    let root = Html::parse_document(html);
    let select = |s: &str| Selector::parse(s).unwrap();
    if root.select(&select(".search-result-list")).next().is_none() {
        return Err(if crate::site_access::is_verification_document(&root) {
            crate::site_access::verification_required()
        } else {
            fail("当前页面未提供站内搜索结果")
        });
    }
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for card in root.select(&select(".search-result-list .recipe")) {
        let Some(link) = card.select(&select(".name a[href]")).next() else {
            continue;
        };
        let Some(raw) = link.value().attr("href") else {
            continue;
        };
        let Ok(absolute) = Url::parse("https://www.xiachufang.com").unwrap().join(raw) else {
            continue;
        };
        let Ok(url) = crate::recipe_import::xiachufang_url(absolute.as_str()) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let text = |s: &str| {
            card.select(&select(s)).next().map(|e| {
                e.text()
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        };
        let title = link
            .text()
            .collect::<String>()
            .trim()
            .chars()
            .take(160)
            .collect::<String>();
        if title.is_empty() {
            continue;
        }
        // On the search page both the rating and the cooked count use class "score".
        let stats = text(".stats").unwrap_or_default();
        let numbers: Vec<String> = card
            .select(&select(".stats .score"))
            .map(|e| e.text().collect::<String>().trim().to_string())
            .collect();
        let rating = if stats.contains("综合评分") {
            numbers
                .first()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| (0.0..=10.0).contains(n))
        } else {
            None
        };
        let made = if stats.contains("做过") {
            numbers
                .last()
                .filter(|_| numbers.len() > 1 || rating.is_none())
                .and_then(|s| s.replace(',', "").parse::<u64>().ok())
        } else {
            None
        };
        rows.push(json!({"id":uuid::Uuid::new_v4().to_string(),"url":url,"title":title,
            "snippet":text(".ing").unwrap_or_default().chars().take(500).collect::<String>(),
            "rating":rating,"madeCount":made,"author":text(".author"),"source":"xiachufang",
            "siteRank":rows.len()+1,"fetchedAt":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()}));
    }
    // This is popularity within the returned first page, not an invented site-wide ranking.
    rows.sort_by(|a, b| b["madeCount"].as_u64().cmp(&a["madeCount"].as_u64()));
    rows.truncate(50);
    Ok(json!(rows))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_cards_preserve_metadata_and_rank_popularity() {
        let out = parse(r#"<a href='/recipe/99/'>unrelated</a><div class='search-result-list'>
          <div class='recipe'><p class='name'><a href='/recipe/1/'>高分</a></p><p class='stats'>综合评分 <span class='score'>9.9</span>（<span class='score'>2</span> 做过）</p><p class='author'>甲</p></div>
          <div class='recipe'><p class='name'><a href='/recipe/2/'>人气</a></p><p class='stats'>综合评分 <span class='score'>8.0</span>（<span class='score'>1,234</span> 做过）</p><p class='author'>乙</p></div>
          <div class='recipe'><p class='name'><a href='https://evil.test/recipe/3/'>恶意</a></p></div>
          <div class='recipe'><p class='name'><a href='/recipe/4/'>未知</a></p></div></div>"#).unwrap();
        assert_eq!(out.as_array().unwrap().len(), 3);
        assert_eq!(out[0]["title"], "人气");
        assert_eq!(out[0]["madeCount"], 1234);
        assert_eq!(out[0]["rating"], 8.0);
        assert_eq!(out[0]["siteRank"], 2);
        assert_eq!(out[2]["madeCount"], Value::Null);
        assert!(parse("<html>验证码</html>").is_err());
    }
    #[test]
    #[ignore = "live public search; run explicitly"]
    fn live_site_search() {
        let result = search("鸡翅").unwrap();
        assert!(!result.as_array().unwrap().is_empty());
        println!("{}", result);
    }
}


#[cfg(test)]
mod western_tests {
    use super::*;

    #[test]
    fn western_candidates_only_link_to_recipes_on_the_selected_site() {
        let base = Url::parse("https://www.bbcgoodfood.com/search?q=pasta").unwrap();
        let html = r#"<main class="search-result--list"><div class="card__content">
            <a href="/recipes/macaroni-cheese">Macaroni cheese</a>
            <a href="/recipes/macaroni-cheese?ref=2">Macaroni cheese again</a>
            <a href="/recipes/collection/pasta-recipes">Collection</a>
            <a href="https://example.org/recipes/pasta">External</a>
        </div></main>"#;
        let rows = parse_western(html, &base, "goodfood");
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["title"], "Macaroni cheese");
        assert_eq!(rows[0]["source"], "goodfood");
        assert!(rows[0]["rating"].is_null());
    }

    #[test]
    #[ignore = "single public search and recipe page per site"]
    fn live_western_search_and_import() {
        for (source, query) in [
            ("giallozafferano", "carbonara"),
            ("recipetineats", "bolognese"),
            ("goodfood", "macaroni cheese"),
        ] {
            let result = search_western(source, query).unwrap();
            let rows = result.as_array().unwrap();
            let first = rows.first().unwrap_or_else(|| panic!("no candidates from {source}"));
            let url = first["url"].as_str().unwrap();
            crate::recipe_import::fetch(url).unwrap_or_else(|e| panic!("{source} {url}: {:?}", e));
            println!("{source}: {} candidates; read {url}", rows.len());
        }
    }
}
