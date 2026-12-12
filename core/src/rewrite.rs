//! The iOS side of a response pass: the same verdicts the Android app applies
//! while X parses an entry, applied to the response itself before the app sees
//! it. Hidden entries leave `entries` / `moduleItems` / a module's `items`.
//! Country flags are drawn by the app next to the name (PikoFlags.x), framed as
//! on Android, not written into the name.

use serde_json::{Map, Value};

use crate::links;
use crate::engine::Engine;

/// The response without the hidden entries, or `None` when
/// nothing changes (the original bytes are kept then).
pub fn without_hidden(body: &[u8], engine: &Engine) -> Option<Vec<u8>> {
    let hides = engine.hid_this_pass;
    let c = &engine.config;
    let posts = c.hide_comm_notes || c.hide_promote_button || c.hide_comm_badge || c.hide_hidden_replies;
    let tabs = !engine.config.explore_tabs_hidden.is_empty() && memchr::memmem::find(body, b"\"SegmentedTimelines\"").is_some();
    let quotes = c.deleted_quotes && memchr::memmem::find(body, b"\"quoted_status_id_str\"").is_some();
    let links = links::mentions_custom_host(body);
    let unshort = c.unshort_url && memchr::memmem::find(body, b"\"expanded_url\"").is_some();
    let hd = c.force_hd && memchr::memmem::find(body, b"\"variants\"").is_some();
    if !hides && !posts && !tabs && !quotes && !links && !unshort && !hd {
        return None;
    }
    let mut v: Value = serde_json::from_slice(body).ok()?;
    let mut changed = false;
    let mut ctx = Ctx { engine, changed: &mut changed, links, in_quote: 0 };
    walk(&mut v, &mut ctx);
    if !changed {
        return None;
    }
    serde_json::to_vec(&v).ok()
}

struct Ctx<'a> {
    engine: &'a Engine,
    changed: &'a mut bool,
    /// The response names a mirror host of X (fxtwitter.com…): its links open in the app.
    links: bool,
    /// Inside a quoted post: X sends only the id of the post a quoted post quotes in turn.
    in_quote: u32,
}

const LISTS: [&str; 4] = ["entries", "moduleItems", "module_items", "items"];

fn walk(v: &mut Value, ctx: &mut Ctx) {
    match v {
        Value::Object(m) => {
            for key in LISTS {
                if let Some(Value::Array(list)) = m.get_mut(key) {
                    let before = list.len();
                    list.retain(|item| !hidden(item, ctx.engine));
                    if list.len() != before {
                        *ctx.changed = true;
                    }
                }
            }
            explore_tabs(m, ctx);
            post_fields(m, ctx);
            for (key, child) in m.iter_mut() {
                let quote = QUOTES.contains(&key.as_str());
                ctx.in_quote += quote as u32;
                walk(child, ctx);
                ctx.in_quote -= quote as u32;
            }
        }
        Value::Array(a) => {
            for child in a.iter_mut() {
                walk(child, ctx);
            }
        }
        _ => {}
    }
}

/// What Android's TweetInfo clears on X's parsed post, cleared in the response:
/// the community note and the "Promote" button.
fn post_fields(m: &mut Map<String, Value>, ctx: &mut Ctx) {
    let c = &ctx.engine.config;
    if c.hide_comm_notes {
        if m.remove("birdwatch_pivot").is_some() {
            *ctx.changed = true;
        }
        if let Some(v @ Value::Bool(true)) = m.get_mut("has_birdwatch_notes") {
            *v = Value::Bool(false);
            *ctx.changed = true;
        }
    }
    if c.hide_promote_button && m.remove("quick_promote_eligibility").is_some() {
        *ctx.changed = true;
    }
    if c.hide_hidden_replies {
        if let Some(v @ Value::Bool(true)) = m.get_mut("hasModeratedReplies") {
            *v = Value::Bool(false);
            *ctx.changed = true;
        }
    }
    if c.deleted_quotes && ctx.in_quote == 0 {
        if let Some(id) = missing_quote(m, ctx.engine) {
            // Android's DeletedQuotes: X leaves a deleted quoted post out, apart from its id in the post that
            // quotes it. Given the tombstone X sends for a quoted post it cannot show, the app draws its own
            // quote box with Twitter's old line in it.
            m.insert("quoted_tweet_results".into(), serde_json::json!({"rest_id": id, "result": {
                "__typename": "TweetTombstone",
                "tombstone": {"__typename": "TextTombstone", "text": {"rtl": false, "text": c.deleted_quote_text, "entities": []}}
            }}));
            *ctx.changed = true;
        }
    }
    if c.unshort_url && !m.contains_key("media_url_https") && !m.contains_key("type") {
        // Android's Urls.unshort: a link entity shows its full address instead of X's shortened text.
        if let (Some(Value::String(full)), Some(Value::String(_))) = (m.get("expanded_url"), m.get("display_url")) {
            let full = full.clone();
            if !full.is_empty() && m.get("display_url").and_then(Value::as_str) != Some(full.as_str()) {
                m.insert("display_url".into(), Value::String(full));
                *ctx.changed = true;
            }
        }
    }
    if c.force_hd {
        // Android's TimelineEntry.timelineVideos: the player gets only the highest-bitrate mp4 (no adaptive stream).
        if let Some(Value::Array(vs)) = m.get_mut("variants") {
            let best = vs
                .iter()
                .enumerate()
                .filter(|(_, v)| v.get("content_type").and_then(Value::as_str) == Some("video/mp4"))
                .max_by_key(|(_, v)| v.get("bitrate").and_then(Value::as_u64).unwrap_or(0))
                .map(|(i, _)| i);
            if let Some(i) = best {
                if vs.len() > 1 {
                    let keep = vs.swap_remove(i);
                    *vs = vec![keep];
                    *ctx.changed = true;
                }
            }
        }
    }
    if ctx.links {
        // Android's HandleCustomDeepLinksPatch: a link entity to fxtwitter.com and the like opens as the
        // x.com link, in the app (the shown text stays the mirror's).
        if let Some(Value::String(u)) = m.get_mut("expanded_url") {
            if let Some(x) = links::custom_link(u) {
                *u = x;
                *ctx.changed = true;
            }
        }
    }
    if c.hide_comm_badge {
        for key in COMMUNITY_RELATIONSHIPS {
            if let Some(Value::Object(r)) = m.get_mut(key) {
                if let Some(role @ Value::String(_)) = r.get_mut("role") {
                    if role.as_str() != Some("NonMember") {
                        *role = Value::String("NonMember".into());
                        *ctx.changed = true;
                    }
                }
            }
        }
    }
}

/// Where a post carries its quoted post: X for iOS's `quoted_tweet_results` (a quoted post's own quote
/// comes as a stub there, or as `nested_quoted_tweet_results`), and the web's `quoted_status_result`.
const QUOTES: [&str; 3] = ["quoted_tweet_results", "nested_quoted_tweet_results", "quoted_status_result"];

/// The id of the quoted post a post (in X's GraphQL form, its fields under "legacy") names but X left
/// out (no quoted post, or one without a result), or that was deleted from this app (X may still send it for a while).
fn missing_quote(m: &Map<String, Value>, engine: &Engine) -> Option<String> {
    if !m.contains_key("rest_id") {
        return None;
    }
    let id = match m.get("legacy").and_then(|l| l.get("quoted_status_id_str")) {
        Some(Value::String(id)) if !id.is_empty() => id.clone(),
        _ => return None,
    };
    let has = |key: &str| matches!(m.get(key).and_then(|q| q.get("result")), Some(Value::Object(_)));
    let gone = id.parse::<i64>().is_ok_and(|n| engine.is_deleted(n));
    (gone || (!has("quoted_tweet_results") && !has("quoted_status_result"))).then_some(id)
}

/// Where a post carries its author's community role (X for Android's JSON mappers).
const COMMUNITY_RELATIONSHIPS: [&str; 4] = [
    "author_community_relationship",
    "quoted_status_author_community_relationship",
    "statuses_author_community_relationship",
    "tweet_community_relationship",
];

/// Android's Customise.typeAheadResponse: the chosen sections of the search type-ahead
/// (`/1.1/search/typeahead.json`) come back empty. `None` when nothing changes.
pub fn typeahead(body: &[u8], engine: &Engine) -> Option<Vec<u8>> {
    let hide = &engine.config.typeahead_hidden;
    if hide.is_empty() {
        return None;
    }
    let mut v: Value = serde_json::from_slice(body).ok()?;
    let m = v.as_object_mut()?;
    let mut changed = false;
    for (choice, key) in [("users", "users"), ("topics", "topics"), ("events", "events"), ("lists", "lists"), ("ordered_section", "ordered_sections")] {
        if !hide.contains(choice) {
            continue;
        }
        if let Some(Value::Array(a)) = m.get_mut(key) {
            if !a.is_empty() {
                a.clear();
                changed = true;
            }
        }
    }
    if !changed {
        return None;
    }
    serde_json::to_vec(&v).ok()
}

/// Android's Customise.exploretabs: the Explore page's tabs (`SegmentedTimelines.timelines`)
/// whose id is chosen leave the tab strip. With every tab hidden Android's Explore is the search
/// bar alone; X for iOS shows an error for a page with no tabs, so the first tab stays (a lone
/// tab has no strip) with nothing in it but its cursors.
fn explore_tabs(m: &mut Map<String, Value>, ctx: &mut Ctx) {
    let hide = &ctx.engine.config.explore_tabs_hidden;
    if hide.is_empty() || m.get("__typename").and_then(Value::as_str) != Some("SegmentedTimelines") {
        return;
    }
    let hidden = |t: &Value| t.get("id").and_then(Value::as_str).is_some_and(|id| hide.contains(id));
    let Some(Value::Array(tabs)) = m.get_mut("timelines") else { return };
    let before = tabs.len();
    if tabs.iter().all(hidden) {
        tabs.truncate(1);
        if let Some(initial) = m.get_mut("initial_timeline") {
            empty_timeline(initial);
        }
        *ctx.changed = true;
        return;
    }
    tabs.retain(|t| !hidden(t));
    if tabs.len() != before {
        *ctx.changed = true;
    }
}

/// Every entry of a timeline's instructions out but its cursors.
fn empty_timeline(v: &mut Value) {
    match v {
        Value::Object(m) => {
            if let Some(Value::Array(entries)) = m.get_mut("entries") {
                entries.retain(|e| {
                    e.get("entry_id").or_else(|| e.get("entryId")).and_then(Value::as_str).is_some_and(|id| id.starts_with("cursor-"))
                });
            }
            for (_, child) in m.iter_mut() {
                empty_timeline(child);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(empty_timeline),
        _ => {}
    }
}

fn hidden(item: &Value, engine: &Engine) -> bool {
    // X for Android sends entryId, X for iOS entry_id.
    item.get("entryId")
        .or_else(|| item.get("entry_id"))
        .and_then(Value::as_str)
        .is_some_and(|id| engine.verdicts.get(id) == Some(&true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn explore_tabs_leave_the_strip() {
        let mut config = Config::initial();
        config = config.overlay(br#"{"exploreTabsHidden":"trending, news"}"#);
        let engine = Engine::new(config, None);
        let body = br#"{"data":{"explore_page":{"page_body":{"__typename":"SegmentedTimelines","initial_timeline":{"id":"for_you"},"timelines":[{"id":"for_you"},{"id":"trending"},{"id":"news"},{"id":"sports"}]}}}}"#;
        let out: Value = serde_json::from_slice(&without_hidden(body, &engine).unwrap()).unwrap();
        let ids: Vec<&str> = out["data"]["explore_page"]["page_body"]["timelines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["for_you", "sports"]);
        // Nothing chosen: the response is left alone.
        let engine = Engine::new(Config::initial(), None);
        assert!(without_hidden(body, &engine).is_none());
        // All hidden: the first tab stays, empty but for its cursors.
        let engine = Engine::new(Config::initial().overlay(br#"{"exploreTabsHidden":"for_you,trending,news,sports"}"#), None);
        let body = br#"{"page_body":{"__typename":"SegmentedTimelines","initial_timeline":{"id":"for_you","timeline":{"timeline":{"instructions":[{"entries":[{"entry_id":"stories-1"},{"entry_id":"cursor-bottom-1"}]}]}}},"timelines":[{"id":"for_you"},{"id":"trending"}]}}"#;
        let out: Value = serde_json::from_slice(&without_hidden(body, &engine).unwrap()).unwrap();
        assert_eq!(out["page_body"]["timelines"].as_array().unwrap().len(), 1);
        let entries = &out["page_body"]["initial_timeline"]["timeline"]["timeline"]["instructions"][0]["entries"];
        assert_eq!(entries.as_array().unwrap().len(), 1);
        assert_eq!(entries[0]["entry_id"], "cursor-bottom-1");
    }

    #[test]
    fn community_badge_and_hidden_replies() {
        let body = br#"{"entries":[{"content":{"itemContent":{"hasModeratedReplies":true,"tweet_results":{"result":{"author_community_relationship":{"role":"Admin","community_results":{}}}}}}}]}"#;
        let engine = Engine::new(Config::initial().overlay(br#"{"hideCommBadge":true,"hideHiddenReplies":true}"#), None);
        let out: Value = serde_json::from_slice(&without_hidden(body, &engine).unwrap()).unwrap();
        let item = &out["entries"][0]["content"]["itemContent"];
        assert_eq!(item["hasModeratedReplies"], false);
        assert_eq!(item["tweet_results"]["result"]["author_community_relationship"]["role"], "NonMember");
        assert!(without_hidden(body, &Engine::new(Config::initial(), None)).is_none());
    }

    #[test]
    fn links_show_their_full_address() {
        let engine = Engine::new(Config::initial().overlay(br#"{"unshortUrl":true}"#), None);
        let body = br#"{"legacy":{"entities":{"urls":[{"display_url":"example.com/a/b\u2026","expanded_url":"https://example.com/a/b/c","url":"https://t.co/y","indices":[0,23]}],
            "media":[{"display_url":"pic.x.com/abc","expanded_url":"https://x.com/a/status/1/photo/1","url":"https://t.co/z","media_url_https":"https://pbs.twimg.com/x.jpg","type":"photo"}]}}}"#;
        let out: Value = serde_json::from_slice(&without_hidden(body, &engine).unwrap()).unwrap();
        assert_eq!(out["legacy"]["entities"]["urls"][0]["display_url"], "https://example.com/a/b/c");
        assert_eq!(out["legacy"]["entities"]["media"][0]["display_url"], "pic.x.com/abc");
    }

    #[test]
    fn mirror_links_open_in_the_app() {
        let e = Engine::new(Config::initial(), None);
        let body = br#"{"legacy":{"entities":{"urls":[{"display_url":"fxtwitter.com/a/status/1","expanded_url":"https://fxtwitter.com/a/status/1","url":"https://t.co/x","indices":[0,23]},
            {"display_url":"example.com","expanded_url":"https://example.com/","url":"https://t.co/y","indices":[24,47]}]}}}"#;
        let out: Value = serde_json::from_slice(&without_hidden(body, &e).unwrap()).unwrap();
        let urls = &out["legacy"]["entities"]["urls"];
        assert_eq!(urls[0]["expanded_url"], "https://x.com/a/status/1");
        assert_eq!(urls[0]["display_url"], "fxtwitter.com/a/status/1");
        assert_eq!(urls[1]["expanded_url"], "https://example.com/");
    }

    #[test]
    fn deleted_quote_gets_the_old_line() {
        let e = Engine::new(Config::initial().overlay(br#"{"deletedQuotes":true,"deletedQuoteText":"Gone."}"#), None);
        // X for iOS's shape: a quoted post's own quote is a stub, or comes as nested_quoted_tweet_results.
        let body = br#"{"entries":[{"content":{"tweet_results":{"result":{"__typename":"Tweet","rest_id":"1",
            "legacy":{"full_text":"a","quoted_status_id_str":"2"}}}}},
            {"content":{"tweet_results":{"result":{"__typename":"Tweet","rest_id":"3","legacy":{"quoted_status_id_str":"4"},
            "quoted_tweet_results":{"rest_id":"4","result":{"__typename":"Tweet","rest_id":"4","legacy":{"quoted_status_id_str":"5"},
              "quoted_tweet_results":{"rest_id":"5"}}}}}}},
            {"content":{"tweet_results":{"result":{"__typename":"Tweet","rest_id":"6","legacy":{"quoted_status_id_str":"7"},
            "quoted_tweet_results":{"rest_id":"7"}}}}}]}"#;
        let out: Value = serde_json::from_slice(&without_hidden(body, &e).unwrap()).unwrap();
        let first = &out["entries"][0]["content"]["tweet_results"]["result"];
        assert_eq!(first["quoted_tweet_results"]["rest_id"], "2");
        assert_eq!(first["quoted_tweet_results"]["result"]["__typename"], "TweetTombstone");
        assert_eq!(first["quoted_tweet_results"]["result"]["tombstone"]["text"]["text"], "Gone.");
        let quoted = &out["entries"][1]["content"]["tweet_results"]["result"]["quoted_tweet_results"]["result"];
        assert_eq!(quoted["rest_id"], "4");
        assert!(quoted["quoted_tweet_results"].get("result").is_none());
        let third = &out["entries"][2]["content"]["tweet_results"]["result"];
        assert_eq!(third["quoted_tweet_results"]["result"]["__typename"], "TweetTombstone");
        let off = Engine::new(Config::initial().overlay(br#"{"deletedQuotes":false}"#), None);
        assert!(without_hidden(body, &off).is_none());
    }

    #[test]
    fn quote_of_post_deleted_here_gets_the_old_line() {
        let mut e = Engine::new(Config::initial().overlay(br#"{"deletedQuotes":true,"deletedQuoteText":"Gone."}"#), None);
        let body = br#"{"entries":[{"content":{"tweet_results":{"result":{"__typename":"Tweet","rest_id":"1",
            "legacy":{"quoted_status_id_str":"2"},
            "quoted_tweet_results":{"rest_id":"2","result":{"__typename":"Tweet","rest_id":"2","legacy":{"full_text":"old"}}}}}}}]}"#;
        assert!(without_hidden(body, &e).is_none());
        e.add_deleted(2);
        let out: Value = serde_json::from_slice(&without_hidden(body, &e).unwrap()).unwrap();
        let q = &out["entries"][0]["content"]["tweet_results"]["result"]["quoted_tweet_results"]["result"];
        assert_eq!(q["tombstone"]["text"]["text"], "Gone.");
    }

    #[test]
    fn typeahead_sections_come_back_empty() {
        let body = br#"{"num_results":3,"users":[{"id":1}],"topics":[{"topic":"nasa"}],"events":[],"lists":[{"id":2}],"ordered_sections":[{"a":1}],"query":"nas"}"#;
        let engine = Engine::new(Config::initial().overlay(br#"{"typeaheadHidden":"topics,ordered_section"}"#), None);
        let out: Value = serde_json::from_slice(&typeahead(body, &engine).unwrap()).unwrap();
        assert_eq!(out["users"].as_array().unwrap().len(), 1);
        assert!(out["topics"].as_array().unwrap().is_empty());
        assert!(out["ordered_sections"].as_array().unwrap().is_empty());
        assert_eq!(out["lists"].as_array().unwrap().len(), 1);
        assert!(typeahead(body, &Engine::new(Config::initial(), None)).is_none());
    }

    #[test]
    fn videos_play_their_best_mp4() {
        let body = br#"{"video_info":{"variants":[{"content_type":"application/x-mpegURL","url":"https://v/pl.m3u8"},{"bitrate":632000,"content_type":"video/mp4","url":"https://v/480x270/a.mp4"},{"bitrate":2176000,"content_type":"video/mp4","url":"https://v/1280x720/b.mp4"},{"bitrate":950000,"content_type":"video/mp4","url":"https://v/640x360/c.mp4"}]}}"#;
        let engine = Engine::new(Config::initial().overlay(br#"{"forceHd":true}"#), None);
        let out: Value = serde_json::from_slice(&without_hidden(body, &engine).unwrap()).unwrap();
        let vs = out["video_info"]["variants"].as_array().unwrap();
        assert_eq!(vs.len(), 1);
        assert_eq!(vs[0]["url"], "https://v/1280x720/b.mp4");
        // Off, or only an adaptive stream: left alone.
        assert!(without_hidden(body, &Engine::new(Config::initial(), None)).is_none());
        let hls = br#"{"video_info":{"variants":[{"content_type":"application/x-mpegURL","url":"https://v/pl.m3u8"}]}}"#;
        assert!(without_hidden(hls, &engine).is_none());
    }
}
