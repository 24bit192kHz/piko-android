//! The one surface both apps call: Android through `jni_api` (JNI), iOS through
//! `ffi` (C). Each binding is a thin wrapper over these functions, so the two
//! apps cannot drift apart: a rule changes here and in nothing else.

use std::sync::{OnceLock, RwLock};

use crate::config::Config;
use crate::country_db::CountryDb;
use crate::engine::{norm_handle, CountryDecision, Engine, Screen, SideEffects};

/// The one engine, created on first use and given the database once `init`
/// runs. Lookups take the read lock; a response pass or a settings change the
/// write lock.
pub fn core() -> &'static RwLock<Engine> {
    static CORE: OnceLock<RwLock<Engine>> = OnceLock::new();
    CORE.get_or_init(|| RwLock::new(Engine::new(Config::initial(), None)))
}

fn write() -> std::sync::RwLockWriteGuard<'static, Engine> {
    core().write().unwrap_or_else(|e| e.into_inner())
}

fn read() -> std::sync::RwLockReadGuard<'static, Engine> {
    core().read().unwrap_or_else(|e| e.into_inner())
}

/// Runs a binding's body; a panic (a bug, or a response shape nobody expected)
/// is caught here and the call answers `default`, so it never reaches the app.
pub fn guard<T, F: FnOnce() -> T>(default: T, f: F) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(default)
}

/// Opens the country database (`piko_countries.db`) once.
pub fn init(db_path: &str) {
    if let Ok(db) = CountryDb::open(db_path) {
        let mut engine = write();
        if engine.db.is_none() {
            engine.db = Some(db);
        }
    }
}

/// A settings snapshot (JSON; keys as `Config::overlay` reads them).
pub fn update_config(json: &str) {
    let mut engine = write();
    engine.config = engine.config.overlay(json.as_bytes());
}

/// Screen kinds the apps report: what the top screen shows.
pub const SCREEN_OTHER: i32 = 0;
pub const SCREEN_BOOKMARKS: i32 = 1;
pub const SCREEN_PROFILE: i32 = 2;

pub fn screen_of(kind: i32, handle: Option<&str>, id: i64) -> Screen {
    match kind {
        SCREEN_BOOKMARKS => Screen::Bookmarks,
        SCREEN_PROFILE => Screen::Profile {
            handle: handle.and_then(norm_handle),
            id: (id > 0).then_some(id),
        },
        _ => Screen::Other,
    }
}

/// The screen the next responses are read for.
pub fn set_screen(kind: i32, handle: Option<&str>, id: i64) {
    write().screen = screen_of(kind, handle, id);
}

/// The posts whose own page is open now (never hidden by muting).
pub fn set_open_posts(ids: &[i64]) {
    let mut engine = write();
    engine.open_posts.clear();
    engine.open_posts.extend(ids.iter().copied().filter(|id| *id > 0));
}

/// Followers known before the core kept them (a list, comma-separated).
pub fn add_followers(csv: &str) -> bool {
    let mut engine = write();
    let Some(db) = engine.db.as_mut() else { return false };
    let mut any = false;
    for h in csv.split(',') {
        any |= db.add_follower(h);
    }
    any
}

pub fn follower_count() -> i32 {
    read().db.as_ref().map_or(0, |db| db.follower_count())
}

/// One pass over a response: verdicts published, side effects returned as JSON
/// (`None` when there are none).
pub fn pre_parse(body: &[u8]) -> Option<String> {
    let fx = write().pre_parse(body);
    side_effects_json(&fx)
}

/// One pass over a response that also returns it rewritten without the hidden
/// entries (iOS: the app then parses only what it shows). `None` for the body
/// means "unchanged".
pub fn rewrite(body: &[u8]) -> (Option<Vec<u8>>, Option<String>) {
    let mut engine = write();
    let fx = engine.pre_parse(body);
    let out = crate::rewrite::without_hidden(body, &engine);
    (out, side_effects_json(&fx))
}

/// `rewrite` for one GraphQL request (iOS): the screen and open post the
/// request names (`request::context`) apply to this response alone, under the
/// same lock, so concurrent requests cannot see each other's screen.
pub fn rewrite_request(url: &str, variables: Option<&str>, body: &[u8]) -> (Option<Vec<u8>>, Option<String>) {
    if url.contains("/search/typeahead") {
        return (crate::rewrite::typeahead(body, &read()), None);
    }
    let (screen, focal) = crate::request::operation_of(url)
        .map(|op| crate::request::context(op, variables))
        .unwrap_or((None, None));
    let mut engine = write();
    let saved_screen = screen.map(|s| std::mem::replace(&mut engine.screen, s));
    let added = focal.filter(|id| engine.open_posts.insert(*id));
    let mut fx = engine.pre_parse(body);
    let out = crate::rewrite::without_hidden(body, &engine);
    // A deleted post's page (DELETED_QUOTES), on the answer as Piko leaves it.
    match crate::request::operation_of(url) {
        Some("ConversationTimeline" | "TweetDetail" | "TweetDetailTimeline") => {
            // More replies for an open page (a cursor) never hold the post itself.
            let more = variables
                .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok())
                .is_some_and(|v| v.get("cursor").and_then(|c| c.as_str()).is_some_and(|c| !c.is_empty()));
            if let (Some(id), false) = (focal, more) {
                if crate::deleted::conversation(&mut engine, id, out.as_deref().unwrap_or(body)) {
                    fx.deleted_page = Some(id);
                }
            }
        }
        Some("DeleteTweet") => crate::deleted::note_delete(&mut engine, variables, body),
        _ => {}
    }
    if let Some(s) = saved_screen {
        engine.screen = s;
    }
    if let Some(id) = added {
        engine.open_posts.remove(&id);
    }
    (out, side_effects_json(&fx))
}

/// 0 keep, 1 hide, 2 no verdict.
pub fn verdict(entry_id: &str) -> i32 {
    match read().verdicts.get(entry_id) {
        Some(false) => 0,
        Some(true) => 1,
        None => 2,
    }
}

/// The country decision for a handle on a given screen (the row's own screen,
/// which may not be the top one): `Some("")` = unknown (a lookup is queued),
/// `Some(reason)` = hide, `None` = keep.
pub fn country_hide_reason_on(handle: &str, screen: Option<Screen>) -> Option<String> {
    let mut engine = write();
    let saved = screen.map(|s| std::mem::replace(&mut engine.screen, s));
    let d = engine.country_decision(Some(handle));
    if let Some(s) = saved {
        engine.screen = s;
    }
    match d {
        CountryDecision::Hide(reason) => Some(reason),
        CountryDecision::Keep => None,
        CountryDecision::Unknown => Some(String::new()),
    }
}

pub fn country_of(handle: &str) -> Option<String> {
    write().db.as_mut().and_then(|db| db.country(handle))
}

pub fn flag_for(country: &str) -> Option<String> {
    read().countries.flag_for(country)
}

pub fn region_kind(country: &str) -> Option<String> {
    read().countries.region_kind(country)
}

/// The hide reason muting gives a post at render time (a row bound later), or `None`.
pub fn muted_reason(text: Option<&str>, id: i64) -> Option<String> {
    read().muted_reason(text, (id > 0).then_some(id))
}

/// The side effects an app applies: `{"logs":[[reason,user,text],…],
/// "lookups":[handle,…],"learned":[[handle,country,accurate],…],"countriesChanged":true}`; `None` when there are none.
pub fn side_effects_json(fx: &SideEffects) -> Option<String> {
    if fx.logs.is_empty() && fx.lookups.is_empty() && !fx.countries_changed && fx.learned.is_empty() && fx.deleted_page.is_none() {
        return None;
    }
    let logs: Vec<serde_json::Value> = fx
        .logs
        .iter()
        .map(|l| serde_json::json!([l.reason, l.username, l.text]))
        .collect();
    let mut m = serde_json::Map::new();
    if !logs.is_empty() {
        m.insert("logs".into(), serde_json::Value::Array(logs));
    }
    if !fx.lookups.is_empty() {
        m.insert("lookups".into(), serde_json::json!(fx.lookups));
    }
    if !fx.learned.is_empty() {
        let learned: Vec<serde_json::Value> = fx.learned.iter().map(|(h, c, a)| serde_json::json!([h, c, a])).collect();
        m.insert("learned".into(), serde_json::Value::Array(learned));
    }
    if fx.countries_changed {
        m.insert("countriesChanged".into(), serde_json::Value::Bool(true));
    }
    if let Some(id) = fx.deleted_page {
        m.insert("deletedPage".into(), serde_json::Value::String(id.to_string()));
    }
    Some(serde_json::Value::Object(m).to_string())
}

/// X's (`cloud` false) or the shared cache's answer for a handle; `country`
/// `None` = it knows none. Returns whether the stored country changed.
pub fn store_put(handle: &str, country: Option<&str>, accurate: bool, cloud: bool) -> bool {
    let mut engine = write();
    let Some(db) = engine.db.as_mut() else { return false };
    if cloud { db.put_from_cloud(handle, country, accurate) } else { db.put_from_x(handle, country, accurate) }
}

/// Whether X (`cloud` false) or the shared cache should be asked about a handle now.
pub fn store_needs(handle: &str, cloud: bool, now_ms: i64) -> bool {
    let mut engine = write();
    let Some(db) = engine.db.as_mut() else { return false };
    if cloud { db.needs_cloud(handle, now_ms) } else { db.needs_x(handle, now_ms) }
}

/// X counts as asked at `at_ms` (the shared cache is marked by its answer).
pub fn store_mark_asked(handle: &str, cloud: bool, at_ms: i64) {
    if cloud {
        return;
    }
    if let Some(db) = write().db.as_mut() {
        db.mark_x_asked_at(handle, at_ms);
    }
}
