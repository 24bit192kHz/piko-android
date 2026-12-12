//! The decision engine: one pass over a raw timeline response produces the
//! same keep/hide verdict per entry that the Java path computes while X parses
//! the entry, with the same side effects (quote bookkeeping, hidden-post
//! memory, hidden-log entries, country lookup requests).
//!
//! The Java path stays compiled in as the fallback for entries the Rust side
//! has no verdict for (a timeline replayed from a cache, or the library
//! missing), so behavior is identical by construction.

use std::collections::{HashMap, HashSet};

use crate::config::Config;
use crate::countries::{ad_label_regex, Countries};
use crate::country_db::CountryDb;
use crate::lru::LruMap;
use crate::scanner::{java_split, JStr, Value, Walker};

/// One post as the engine needs it, extracted from the raw response JSON.
#[derive(Debug, Default, Clone)]
pub struct TweetView {
    pub id: Option<i64>,
    pub username: Option<String>,
    /// The author as X sent it (relationship and withheld fields included).
    pub author: Option<UserView>,
    pub paid_promotion: Option<bool>,
    pub text: Option<String>,
    pub reply_to_id: Option<i64>,
    pub reply_to_handle: Option<String>,
    pub quoted: Option<Box<TweetView>>,
    pub reposted: Option<Box<TweetView>>,
}

/// One account as X sends it with a post or in a list.
#[derive(Debug, Default, Clone)]
pub struct UserView {
    pub id: Option<i64>,
    pub handle: Option<String>,
    /// You follow them (`None`: X did not say, which counts as "not known").
    pub following: Option<bool>,
    /// They follow you.
    pub followed_by: Option<bool>,
    /// Withheld in your country (X's withheld scope "user").
    pub withheld: bool,
}

impl UserView {
    fn merge(own: UserView, result: Option<UserView>) -> UserView {
        let Some(r) = result else { return own };
        UserView {
            id: own.id.or(r.id),
            handle: own.handle.or(r.handle),
            following: own.following.or(r.following),
            followed_by: own.followed_by.or(r.followed_by),
            withheld: own.withheld || r.withheld,
        }
    }
}

/// The screen a response is read for: some rules depend on it (nothing you
/// bookmarked is hidden in your bookmarks; an account's own profile shows its
/// posts and replies whatever the country filter says).
#[derive(Debug, Default, Clone, PartialEq)]
pub enum Screen {
    #[default]
    Other,
    Bookmarks,
    /// A profile, by handle (normalized) and/or id.
    Profile { handle: Option<String>, id: Option<i64> },
}

/// A hidden-log entry, applied by the Java `HiddenPostsLog` exactly as its own
/// path would record it.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub reason: String,
    pub username: Option<String>,
    pub text: Option<String>,
}

/// What one response pass produced besides verdicts.
#[derive(Debug, Default)]
pub struct SideEffects {
    pub logs: Vec<LogEntry>,
    pub lookups: Vec<String>,
    /// New accounts that follow you were learned: rows on screen need a new look.
    pub countries_changed: bool,
    /// Countries X itself sent (an account's "about" data): (handle, country, accurate).
    /// The apps share these with the cache, as they do X's answers to their own lookups.
    pub learned: Vec<(String, String, bool)>,
    /// The open conversation's post is known deleted: the app draws the "deleted" line under it (crate::deleted).
    pub deleted_page: Option<i64>,
}

/// The country decision for a handle, mirroring `CountryFilter.hideReason`:
/// the blocked-country reason, or `Unknown` (a lookup gets queued) when the
/// country is not known yet, or `Keep`.
pub enum CountryDecision {
    Hide(String),
    Keep,
    Unknown,
}

pub struct Engine {
    pub config: Config,
    pub countries: Countries,
    pub db: Option<CountryDb>,
    /// entryId → hide? Verdicts survive across responses; the map is cleared
    /// whole when it grows past the cap, so a replayed old entry falls back to
    /// the Java path (still the same decision).
    pub verdicts: HashMap<String, bool>,
    /// The last `pre_parse` hid at least one entry (the iOS rewrite then has entries to drop).
    pub hid_this_pass: bool,
    /// id → the post it quotes (LRU 20k, as the Java original).
    pub quotes: LruMap<i64, i64>,
    /// Posts hidden here (LRU 20k, as the Java original).
    pub hidden: LruMap<i64, ()>,
    /// Module ids whose "Posts For You" items were hidden (persistent, as the
    /// Java static set).
    pub posts_for_you_modules: HashSet<String>,
    /// Handles whose country is unknown and that a post has just shown (the
    /// Java path calls `CountryLookup.request` for each; deduplicated).
    lookups: HashSet<String>,
    /// The screen responses are read for now.
    pub screen: Screen,
    /// Posts whose own page is open: never hidden by muted words, there or anywhere.
    pub open_posts: HashSet<i64>,
    /// User id → handle as X sent them (a profile opened by id is matched to its posts).
    pub handles: LruMap<i64, String>,
    /// Accounts withheld in your country, by id (newest kept).
    pub withheld: LruMap<i64, ()>,
    /// Posts deleted from this app when there is no database to keep them in.
    deleted: HashSet<i64>,
    countries_changed: bool,
}

const VERDICT_CAP: usize = 20_000;
const QUOTES_CAP: usize = 20_000;
const HIDDEN_CAP: usize = 20_000;
const ID_CAP: usize = 2_000;

impl Engine {
    pub fn new(config: Config, db: Option<CountryDb>) -> Engine {
        Engine {
            config,
            countries: Countries::new(),
            db,
            verdicts: HashMap::new(),
            hid_this_pass: false,
            quotes: LruMap::new(QUOTES_CAP),
            hidden: LruMap::new(HIDDEN_CAP),
            posts_for_you_modules: HashSet::new(),
            lookups: HashSet::new(),
            screen: Screen::Other,
            open_posts: HashSet::new(),
            handles: LruMap::new(ID_CAP),
            withheld: LruMap::new(ID_CAP),
            deleted: HashSet::new(),
            countries_changed: false,
        }
    }

    // ------------------------------------------------------------------ //
    // Response pre-pass
    // ------------------------------------------------------------------ //

    /// Walks a response and publishes a verdict for every entry it carries.
    /// Returns the side effects the Java side must apply (log entries and
    /// lookup requests), in the order the Java path would produce them.
    pub fn pre_parse(&mut self, body: &[u8]) -> SideEffects {
        let mut fx = SideEffects::default();
        self.hid_this_pass = false;
        // Past the cap the old verdicts go before this response's are written, never after.
        if self.verdicts.len() > VERDICT_CAP {
            self.verdicts.clear();
        }
        // X's own "about this account" answers (any response, entries or not).
        if memchr::memmem::find(body, b"\"account_based_in\"").is_some() {
            self.collect_about(body, &mut fx);
        }
        if !Walker::mentions_entries(body) {
            fx.countries_changed = std::mem::take(&mut self.countries_changed);
            return fx;
        }
        // Withheld accounts are rare: one byte search decides whether the users need a look.
        if memchr::memmem::find(body, b"\"withheld_scope\":\"user\"").is_some() {
            self.collect_withheld(body);
        }
        let mut w = Walker::new(body);
        let _ = walk_any(&mut w, self, &mut fx);
        fx.lookups = self.lookups.drain().collect();
        fx.countries_changed = std::mem::take(&mut self.countries_changed);
        fx
    }

    /// Every user object carrying X's "account based in" answer: stored as X's
    /// answer, as the lookups store it (`CountryLookup.lookupX`).
    fn collect_about(&mut self, body: &[u8], fx: &mut SideEffects) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return };
        let Some(db) = self.db.as_mut() else { return };
        let mut stack = vec![&v];
        while let Some(v) = stack.pop() {
            match v {
                serde_json::Value::Object(m) => {
                    let about = m.get("about_profile");
                    let country = about.and_then(|a| a.get("account_based_in")).and_then(|c| c.as_str());
                    let handle = m
                        .get("core")
                        .and_then(|c| c.get("screen_name"))
                        .or_else(|| m.get("legacy").and_then(|l| l.get("screen_name")))
                        .and_then(|h| h.as_str())
                        .and_then(norm_handle);
                    if let (Some(country), Some(handle)) = (country.filter(|c| !c.is_empty()), handle) {
                        let accurate = about.and_then(|a| a.get("location_accurate")).and_then(|b| b.as_bool()) != Some(false);
                        if db.put_from_x(&handle, Some(country), accurate) {
                            self.countries_changed = true;
                        }
                        fx.learned.push((handle, country.to_string(), accurate));
                    }
                    stack.extend(m.values());
                }
                serde_json::Value::Array(a) => stack.extend(a.iter()),
                _ => {}
            }
        }
    }

    /// Every user object marked withheld in your country, wherever it sits in the response.
    fn collect_withheld(&mut self, body: &[u8]) {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return };
        let mut stack = vec![&v];
        while let Some(v) = stack.pop() {
            match v {
                serde_json::Value::Object(m) => {
                    let scope = m.get("legacy").and_then(|l| l.get("withheld_scope")).or_else(|| m.get("withheld_scope"));
                    if scope.and_then(|s| s.as_str()) == Some("user") {
                        let id = m.get("rest_id").or_else(|| m.get("id_str")).and_then(|i| match i {
                            serde_json::Value::String(s) => s.parse::<i64>().ok(),
                            serde_json::Value::Number(n) => n.as_i64(),
                            _ => None,
                        });
                        if let Some(id) = id.filter(|id| *id > 0) {
                            self.withheld.remove(&id);
                            self.withheld.insert(id, ());
                        }
                    }
                    stack.extend(m.values());
                }
                serde_json::Value::Array(a) => stack.extend(a.iter()),
                _ => {}
            }
        }
    }

    /// `Withheld.hideEntry`: the row of a withheld account ("…user-<id>…").
    pub fn withheld_entry(&mut self, entry_id: &str) -> bool {
        if !self.config.hide_withheld || self.withheld.len() == 0 || !entry_id.contains("user-") {
            return false;
        }
        let mut rest = entry_id;
        while let Some(at) = rest.find("user-") {
            let before_ok = at == 0 || rest.as_bytes()[at - 1] == b'-';
            let digits: &str = &rest[at + 5..];
            let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            let after_ok = end == digits.len() || digits.as_bytes()[end] == b'-';
            if before_ok && after_ok && end > 0 {
                if let Ok(id) = digits[..end].parse::<i64>() {
                    if self.withheld.contains(&id) {
                        return true;
                    }
                }
            }
            rest = &rest[at + 5..];
        }
        false
    }

    /// `CountryExceptions.noteAuthor`: the author's id and handle, and whether they follow you.
    pub fn note_author(&mut self, user: Option<&UserView>) {
        let Some(u) = user else { return };
        let Some(h) = u.handle.as_deref().and_then(norm_handle) else { return };
        if let Some(id) = u.id.filter(|id| *id > 0) {
            self.handles.insert(id, h.clone());
        }
        if u.followed_by == Some(true) {
            if let Some(db) = self.db.as_mut() {
                if db.add_follower(&h) {
                    self.countries_changed = true;
                }
            }
        }
    }

    /// The handle of the profile on screen, if a profile is the screen.
    fn profile_owner(&mut self) -> Option<String> {
        match self.screen.clone() {
            Screen::Profile { handle: Some(h), .. } => Some(h),
            Screen::Profile { handle: None, id: Some(id) } => self.handles.get(&id).cloned(),
            _ => None,
        }
    }

    /// `CountryExceptions.ownProfile`: this author's profile is the screen.
    pub fn own_profile(&mut self, handle: Option<&str>) -> bool {
        let Some(h) = handle.and_then(norm_handle) else { return false };
        self.profile_owner().as_deref() == Some(h.as_str())
    }

    /// A post deleted from this app, or found gone (crate::deleted).
    pub fn add_deleted(&mut self, id: i64) {
        match self.db.as_mut() {
            Some(db) => db.add_deleted(id),
            None => {
                self.deleted.insert(id);
            }
        }
    }

    pub fn is_deleted(&self, id: i64) -> bool {
        self.db.as_ref().map_or_else(|| self.deleted.contains(&id), |db| db.is_deleted(id))
    }

    /// `CountryExceptions.exempt`: the country filter leaves this author alone here.
    pub fn exempt(&mut self, handle: &str) -> bool {
        let Some(h) = norm_handle(handle) else { return false };
        if self.config.country_allowed.contains(&h) {
            return true;
        }
        if self.config.country_allow_followers && self.db.as_ref().is_some_and(|db| db.is_follower(&h)) {
            return true;
        }
        if self.screen == Screen::Bookmarks {
            return true;
        }
        self.profile_owner().as_deref() == Some(h.as_str())
    }

    /// `MutedWords.reasonFor`: a muted post or a muted word, unless the post's page is open.
    pub fn muted_reason(&self, text: Option<&str>, id: Option<i64>) -> Option<String> {
        if id.is_some_and(|id| self.open_posts.contains(&id)) {
            return None;
        }
        if id.is_some_and(|id| self.config.muted_ids.contains(&id)) {
            return Some("Muted post".into());
        }
        let w = self.config.muted_words.match_in(text?)?;
        Some(format!("Muted word: {w}"))
    }

    fn muted_active(&self) -> bool {
        !self.config.muted_words.is_empty() || !self.config.muted_ids.is_empty()
    }

    /// `TimelineEntry.authorUnfollowed`: X says explicitly that you don't follow the author, and it isn't you.
    fn author_unfollowed(&self, tweet: Option<&TweetView>) -> bool {
        let Some(u) = tweet.and_then(|t| t.author.as_ref()) else { return false };
        if u.following != Some(false) || self.config.me == 0 {
            return false;
        }
        u.id.is_some_and(|id| id != self.config.me)
    }

    // ------------------------------------------------------------------ //
    // Decisions (the Java original's order)
    // ------------------------------------------------------------------ //

    /// `TimelineEntry.isEntryIdRemove`: the string rules on the entry id.
    /// `tweet` is the entry's shown post (`None` for a module or non-tweet
    /// entry, exactly what `takeEntryTweet` leaves for it). Some `String`
    /// describing which rule fired, or `None` to keep.
    pub fn entry_id_reason(
        &mut self,
        entry_id: &str,
        tweet: Option<&TweetView>,
        fx: &mut SideEffects,
    ) -> Option<String> {
        let parts = java_split(entry_id, b'-');
        if parts.is_empty() {
            return None;
        }
        let first = parts[0];
        if first != "cursor" && first != "Guide" && !first.starts_with("semantic_core") {
            // Ads from accounts on the "Allow ads from" list are kept.
            let remove_ads = self.config.hide_ads && !self.is_ad_allowed(tweet);
            if (entry_id.contains("promoted") || (first == "conversationthread" && parts.len() == 3))
                && remove_ads
            {
                self.log_promoted(tweet, fx);
                return Some("Promoted".into());
            }
            if (first == "superhero" || first == "eventsummary") && self.config.hide_ads {
                return Some("superhero/eventsummary".into());
            }
            if entry_id.contains("rtb") && remove_ads {
                self.log_promoted(tweet, fx);
                return Some("Promoted".into());
            }
            if first.starts_with("tweetdetail") && self.config.hide_detailed_posts {
                return Some("tweetdetail".into());
            }
            if first == "bookmarked" && self.config.hide_rbmk {
                return Some("bookmarked".into());
            }
            if entry_id.starts_with("community-to-join") && self.config.hide_ctj {
                return Some("community-to-join".into());
            }
            if entry_id.starts_with("who-to-follow") && self.config.hide_wtf {
                return Some("who-to-follow".into());
            }
            if entry_id.starts_with("who-to-subscribe") && self.config.hide_cts {
                return Some("who-to-subscribe".into());
            }
            if entry_id.starts_with("pinned-tweets") && self.config.hide_pinned_posts {
                return Some("pinned-tweets".into());
            }
            if entry_id.starts_with("messageprompt-") && self.config.hide_premium_prompt {
                return Some("messageprompt".into());
            }
            if (entry_id.starts_with("main-event-") || first == "pivot") && self.config.hide_ads {
                return Some("main-event/pivot".into());
            }
            if first == "toptabsrpusermodule" && self.config.hide_top_people_search {
                return Some("top-people".into());
            }
            if entry_id.starts_with("stories") && self.config.hide_todays_news {
                return Some("stories".into());
            }
            if (first == "trend" || first == "trends") && self.config.hide_explore_trends {
                return Some("trend".into());
            }
            if self.config.hide_explore_posts_for_you {
                // Explore's "Posts For You" items: "tweet-<module>-tweet-<post>"
                // (all digits), parsed before the module entry "tweet-<module>".
                if parts.len() == 4
                    && first == "tweet"
                    && parts[2] == "tweet"
                    && !parts[1].is_empty()
                    && parts[1].bytes().all(|b| b.is_ascii_digit())
                    && !parts[3].is_empty()
                    && parts[3].bytes().all(|b| b.is_ascii_digit())
                {
                    self.posts_for_you_modules.insert(parts[1].to_string());
                    return Some("posts-for-you".into());
                }
                if first == "tweet"
                    && parts.len() == 2
                    && self.posts_for_you_modules.remove(parts[1])
                {
                    return Some("posts-for-you".into());
                }
            }
        }
        None
    }

    fn log_promoted(&mut self, tweet: Option<&TweetView>, fx: &mut SideEffects) {
        let (username, text) = match tweet {
            Some(t) => (t.username.clone(), t.text.clone()),
            None => (None, None),
        };
        fx.logs.push(LogEntry {
            reason: "Promoted".into(),
            username,
            text,
        });
    }

    /// Whether the post's author is on the "Allow ads from" list.
    pub fn is_ad_allowed(&self, tweet: Option<&TweetView>) -> bool {
        match tweet {
            Some(t) => match &t.username {
                Some(u) => self.config.allow_list.contains(&u.to_lowercase()),
                None => false,
            },
            None => false,
        }
    }

    /// The shown post and the quote it carries, as `takeEntryTweet` derives
    /// them: a repost shows its original (the post the original quotes counts
    /// as the quote); otherwise the post itself, with its own quote.
    fn shown_and_quoted(outer: &TweetView) -> (Option<&TweetView>, Option<&TweetView>) {
        if outer.quoted.is_some() {
            return (Some(outer), outer.quoted.as_deref());
        }
        if let Some(original) = &outer.reposted {
            return (Some(original), original.quoted.as_deref());
        }
        (Some(outer), None)
    }

    /// `SponsoredPosts.shouldHide`: the reason a shown post (and the quote it
    /// carries) must leave the timeline, or `None` to keep it.
    pub fn should_hide(
        &mut self,
        shown: &TweetView,
        quoted: Option<&TweetView>,
        fx: &mut SideEffects,
    ) -> Option<String> {
        self.note_author(shown.author.as_ref());
        if let Some(q) = quoted {
            self.note_author(q.author.as_ref());
        }
        // Nothing you bookmarked is hidden in your bookmarks.
        if self.screen == Screen::Bookmarks {
            return None;
        }
        // The post whose page is open is always shown, whatever would hide it elsewhere (its country,
        // an ad label, a reply to a post hidden earlier): its page would otherwise come up empty.
        if shown.id.is_some_and(|id| self.open_posts.contains(&id)) {
            return None;
        }
        let ads_hiding = self.config.hide_paid_partnership || self.config.hide_ad_label;
        let mut reason = if ads_hiding { self.ad_reason(shown) } else { None };
        if reason.is_none() {
            if let CountryDecision::Hide(r) = self.country_decision(shown.username.as_deref()) {
                reason = Some(r);
            }
        }
        if reason.is_none() {
            if let Some(q) = quoted {
                let mut q_reason = if ads_hiding { self.ad_reason(q) } else { None };
                if q_reason.is_none() {
                    if let CountryDecision::Hide(r) = self.country_decision(q.username.as_deref()) {
                        q_reason = Some(r);
                    }
                }
                if let Some(r) = q_reason {
                    // "Quoted " with the reason's first character lowercased.
                    let mut decap = String::with_capacity(r.len() + 7);
                    decap.push_str("Quoted ");
                    let mut chars = r.chars();
                    if let Some(c) = chars.next() {
                        decap.extend(c.to_lowercase());
                        decap.push_str(chars.as_str());
                    }
                    reason = Some(decap);
                }
            }
        }
        if let (Some(id), Some(quoted_id)) = (shown.id, quoted.and_then(|q| q.id)) {
            self.quotes.insert(id, quoted_id);
        }
        if reason.is_none() {
            if let Some(quoted_id) = quoted.and_then(|q| q.id) {
                if self.config.muted_quotes.contains(&quoted_id) {
                    reason = Some("Quote of a muted post".into());
                }
            }
        }
        // An account's replies are shown on its own profile, whoever they answer.
        if reason.is_none() && !self.own_profile(shown.username.as_deref()) {
            reason = self.reply_reason(shown);
        }
        if reason.is_none() && self.muted_active() {
            reason = self.muted_reason(shown.text.as_deref(), shown.id);
            if reason.is_none() {
                if let Some(q) = quoted {
                    if let Some(r) = self.muted_reason(q.text.as_deref(), q.id) {
                        reason = Some(format!("Quote: {r}"));
                    }
                }
            }
        }
        if reason.is_some() {
            if let Some(id) = shown.id {
                self.hidden.insert(id, ());
            }
            fx.logs.push(LogEntry {
                reason: reason.clone().unwrap_or_default(),
                username: shown.username.clone(),
                text: shown.text.clone(),
            });
        }
        reason
    }

    /// `SponsoredPosts.adReason`: "Paid partnership" or "Ad label", after the
    /// allow-list check. `None` when the post is not a hidden kind of ad.
    fn ad_reason(&mut self, tweet: &TweetView) -> Option<String> {
        if self.is_ad_allowed(Some(tweet)) {
            return None;
        }
        if self.config.hide_paid_partnership && tweet.paid_promotion == Some(true) {
            return Some("Paid partnership".into());
        }
        if self.config.hide_ad_label && self.has_ad_label(tweet) {
            return Some("Ad label".into());
        }
        None
    }

    /// A line that is nothing but an ad word, decorated with non-letters.
    fn has_ad_label(&self, tweet: &TweetView) -> bool {
        let Some(text) = &tweet.text else { return false };
        for line in text.split('\n') {
            if ad_label_regex().is_match(line.trim()) {
                return true;
            }
        }
        false
    }

    /// `CountryFilter.hideReason` minus the UI side effects: the blocked
    /// country reason, queueing a lookup for an unknown author. A missing
    /// handle or an empty blocked list keeps the post and requests nothing,
    /// exactly as the Java original.
    pub fn country_decision(&mut self, handle: Option<&str>) -> CountryDecision {
        let Some(handle) = handle else { return CountryDecision::Keep };
        if self.config.blocked_countries.is_empty() || !self.config.country_block_enabled {
            return CountryDecision::Keep;
        }
        if self.exempt(handle) {
            return CountryDecision::Keep;
        }
        let country = match &mut self.db {
            Some(db) => db.country(handle),
            None => None,
        };
        let Some(country) = country else {
            self.lookups.insert(handle.to_string());
            return CountryDecision::Unknown;
        };
        if self.countries.is_blocked(&country, &self.config.blocked_countries) {
            CountryDecision::Hide(format!("Account based in {country}"))
        } else {
            CountryDecision::Keep
        }
    }

    /// `SponsoredPosts.replyReason`: replies to hidden posts go too.
    fn reply_reason(&mut self, tweet: &TweetView) -> Option<String> {
        if !self.config.hide_replies_to_hidden {
            return None;
        }
        if let Some(parent_id) = tweet.reply_to_id {
            if self.hidden.contains(&parent_id) {
                return Some("Reply to a hidden post".into());
            }
        }
        if let Some(parent_handle) = &tweet.reply_to_handle {
            if !self.config.allow_list.contains(&parent_handle.to_lowercase()) {
                if let CountryDecision::Hide(why) = self.country_decision(Some(parent_handle)) {
                    return Some(format!("Reply to @{parent_handle} ({why})"));
                }
            }
        }
        None
    }

    // ------------------------------------------------------------------ //
    // JNI-facing state helpers
    // ------------------------------------------------------------------ //

    pub fn is_hidden(&mut self, id: i64) -> bool {
        self.hidden.contains(&id)
    }

    pub fn quoted_of(&mut self, id: i64) -> Option<i64> {
        self.quotes.get(&id).copied()
    }

    pub fn remember_quote(&mut self, id: i64, quoted_id: i64) {
        self.quotes.insert(id, quoted_id);
    }

    pub fn remember_hidden(&mut self, id: i64) {
        self.hidden.insert(id, ());
    }

    pub fn is_quote_muted(&self, quoted_id: i64) -> bool {
        self.config.muted_quotes.contains(&quoted_id)
    }
}

// ---------------------------------------------------------------------- //
// Raw JSON walking
// ---------------------------------------------------------------------- //

/// Nesting deeper than this is skipped whole (serde_json's own limit): the walk recurses on the
/// thread's stack, and a stack overflow cannot be caught.
const MAX_DEPTH: u32 = 128;

thread_local! {
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// One level of the walk; `None` past `MAX_DEPTH`.
struct Depth;

impl Depth {
    fn enter() -> Option<Depth> {
        DEPTH.with(|d| {
            if d.get() >= MAX_DEPTH {
                return None;
            }
            d.set(d.get() + 1);
            Some(Depth)
        })
    }
}

impl Drop for Depth {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

/// Walks any JSON value, evaluating every entry-shaped object it finds.
fn walk_any<'a>(w: &mut Walker<'a>, engine: &mut Engine, fx: &mut SideEffects) -> Option<Value<'a>> {
    w.peek()?;
    let Some(_depth) = Depth::enter() else {
        w.skip_value();
        return Some(Value::Null);
    };
    match w.peek()? {
        b'{' => {
            w.pos += 1;
            walk_object(w, engine, fx)
        }
        b'[' => {
            w.pos += 1;
            let _ = w.array_items(|w| {
                let _ = walk_any(w, engine, fx);
                Some(())
            });
            Some(Value::Array)
        }
        _ => {
            w.skip_value();
            Some(Value::Null)
        }
    }
}

/// One object: an entry or a module item when it has an `entryId`, else a
/// container to descend into.
fn walk_object<'a>(
    w: &mut Walker<'a>,
    engine: &mut Engine,
    fx: &mut SideEffects,
) -> Option<Value<'a>> {
    let mut entry_id: Option<String> = None;
    let mut content_start: Option<usize> = None;
    let mut item_start: Option<usize> = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        // X for iOS spells it entry_id; same ids, same rules.
        b"entryId" | b"entry_id" => {
            if let Some(s) = w.member_str() {
                entry_id = Some(s.to_str_lossy());
            }
            Some(Value::Null)
        }
        b"content" => {
            // Consumed after the object closes; the members loop only records
            // where it starts.
            content_start = Some(w.pos);
            w.skip_value();
            Some(Value::Null)
        }
        b"item" => {
            item_start = Some(w.pos);
            w.skip_value();
            Some(Value::Null)
        }
        _ => {
            // Descend into containers; skip scalars whole.
            match w.peek() {
                Some(b'{') => match Depth::enter() {
                    Some(_depth) => {
                        w.pos += 1;
                        let _ = walk_object(w, engine, fx);
                    }
                    None => w.skip_value(),
                },
                Some(b'[') => {
                    w.pos += 1;
                    let _ = w.array_items(|w| {
                        let _ = walk_any(w, engine, fx);
                        Some(())
                    });
                }
                _ => {
                    w.skip_value();
                }
            }
            Some(Value::Null)
        }
    });

    let Some(entry_id) = entry_id else { return Some(Value::Object) };
    // A module item: entryId + item(itemContent).
    if let Some(item_start) = item_start {
        let mut iw = Walker::new_at(w.b, item_start);
        let tweet = tweet_from_container(&mut iw);
        evaluate(engine, &entry_id, tweet, fx);
        return Some(Value::Object);
    }
    // A timeline entry: entryId + content. `handle_content` evaluates every
    // entry, including one whose content holds no tweet (a cursor, a user
    // item): the Java path decides those too, so they publish a verdict.
    if let Some(content_start) = content_start {
        let mut cw = Walker::new_at(w.b, content_start);
        let _ = handle_content(&mut cw, engine, &entry_id, fx);
    } else {
        // An entry with no content at all: entry-id rules only.
        evaluate(engine, &entry_id, None, fx);
    }
    Some(Value::Object)
}

/// An entry's `content`: a module (its items, then the entry itself with no
/// tweet of its own), or a single item's content.
fn handle_content<'a>(
    w: &mut Walker<'a>,
    engine: &mut Engine,
    entry_id: &str,
    fx: &mut SideEffects,
) -> Option<Value<'a>> {
    let mut had_items = false;
    let mut had_item_content = false;
    // The module's first post: whether X says you don't follow its author.
    let mut starter: Option<(bool, Option<String>, Option<String>)> = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"items" => {
            had_items = true;
            let _ = w.array_items(|w| {
                // A module item: {entryId, item: {itemContent: {tweet_results…}}}.
                let mut item_entry_id: Option<String> = None;
                let mut tweet: Option<TweetView> = None;
                let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                    // X for iOS spells it entry_id; same ids, same rules.
                    b"entryId" | b"entry_id" => {
                        if let Some(s) = w.member_str() {
                            item_entry_id = Some(s.to_str_lossy());
                        }
                        Some(Value::Null)
                    }
                    b"item" => {
                        tweet = tweet_from_container(w);
                        Some(Value::Null)
                    }
                    _ => None,
                });
                if let Some(id) = item_entry_id {
                    if starter.is_none() && engine.config.hide_unfollowed_threads {
                        let shown = tweet.as_ref().and_then(|t| Engine::shown_and_quoted(t).0).cloned();
                        let unfollowed = engine.author_unfollowed(shown.as_ref());
                        starter = Some((unfollowed, shown.as_ref().and_then(|t| t.username.clone()), shown.and_then(|t| t.text)));
                    }
                    evaluate(engine, &id, tweet, fx);
                }
                Some(())
            });
            Some(Value::Null)
        }
        b"itemContent" => {
            had_item_content = true;
            let tweet = tweet_from_container(w);
            evaluate(engine, entry_id, tweet, fx);
            Some(Value::Null)
        }
        b"content" => {
            // The legacy timeline's item content is nested one level deeper
            // (content.content.tweetResult).
            had_item_content = true;
            let tweet = tweet_from_container(w);
            evaluate(engine, entry_id, tweet, fx);
            Some(Value::Null)
        }
        _ => None,
    });
    // A module entry itself: decided after its items, with no tweet of its own
    // (what `takeEntryTweet` leaves for it, since the last item took it).
    if had_items {
        evaluate(engine, entry_id, None, fx);
        // Threads started by someone you don't follow (Twitter's old rule for the home timeline).
        if let Some((true, username, text)) = starter {
            if entry_id.starts_with("home-conversation-")
                && engine.config.hide_unfollowed_threads
                && engine.verdicts.get(entry_id) == Some(&false)
            {
                fx.logs.push(LogEntry { reason: "Thread started by someone you don't follow".into(), username, text });
                engine.verdicts.insert(entry_id.to_string(), true);
                engine.hid_this_pass = true;
            }
        }
    } else if !had_item_content {
        // A content with neither items nor a tweet (a cursor, a user item):
        // entry-id rules only, like the Java checkEntry sees it.
        evaluate(engine, entry_id, None, fx);
    }
    Some(Value::Object)
}

/// One entry's verdict: the entry-id rules, then the shown post's reasons.
/// Publishes the verdict and queues the same side effects as the Java path.
fn evaluate(engine: &mut Engine, entry_id: &str, tweet: Option<TweetView>, fx: &mut SideEffects) {
    let mut hide = false;
    if engine.entry_id_reason(entry_id, tweet.as_ref(), fx).is_some() {
        hide = true;
    }
    if !hide {
        if let Some(t) = &tweet {
            let (shown, quoted) = Engine::shown_and_quoted(t);
            if let Some(shown) = shown {
                if engine.should_hide(shown, quoted, fx).is_some() {
                    hide = true;
                }
            }
        }
    }
    if !hide && engine.withheld_entry(entry_id) {
        hide = true;
    }
    engine.verdicts.insert(entry_id.to_string(), hide);
    engine.hid_this_pass |= hide;
}

// ---------------------------------------------------------------------- //
// Extraction
// ---------------------------------------------------------------------- //

/// The tweet of an item-ish object, in every shape X sends:
/// the GraphQL `itemContent.tweet_results`, the legacy `content.tweetResult`,
/// and the one more nesting the legacy timeline puts around both.
fn tweet_from_container(w: &mut Walker) -> Option<TweetView> {
    let Some(_depth) = Depth::enter() else {
        w.skip_value();
        return None;
    };
    let mut found = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"tweet_results" | b"tweetResult" => {
            found = tweet_from_results(w);
            Some(Value::Null)
        }
        b"itemContent" | b"content" => {
            if found.is_none() {
                found = tweet_from_container(w);
                if found.is_some() {
                    // Consumed by the recursion.
                }
            } else {
                w.skip_value();
            }
            Some(Value::Null)
        }
        _ => None,
    });
    found
}

/// `tweet_results` / `quoted_status_result` / `retweeted_status_result` (X for iOS:
/// `quoted_tweet_results`, `retweeted_status_results`):
/// `{"result": <tweet or visibility wrapper>}`.
fn tweet_from_results(w: &mut Walker) -> Option<TweetView> {
    let Some(_depth) = Depth::enter() else {
        w.skip_value();
        return None;
    };
    let mut found = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"result" => {
            found = extract_tweet(w);
            Some(Value::Null)
        }
        _ => None,
    });
    found
}

/// A `result` object: a plain tweet, or a `TweetWithVisibilityResults` wrapper
/// whose inner `tweet` X parses through the same JsonApiTweet mapper (so the
/// Java hooks see the inner tweet; the wrapper's own fields are ignored).
fn extract_tweet(w: &mut Walker) -> Option<TweetView> {
    let Some(_depth) = Depth::enter() else {
        w.skip_value();
        return None;
    };
    let mut tv = TweetView::default();
    let mut legacy_text: Option<String> = None;
    let mut top_text: Option<String> = None;
    let mut inner: Option<TweetView> = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"rest_id" => {
            tv.id = w.member_i64().filter(|id| *id > 0);
            Some(Value::Null)
        }
        b"content_disclosure" => {
            tv.paid_promotion = disclosure_paid(w);
            Some(Value::Null)
        }
        b"core" => {
            tv.author = user_from_core(w);
            tv.username = tv.author.as_ref().and_then(|u| u.handle.clone());
            Some(Value::Null)
        }
        b"legacy" => {
            let (text, reply_to_id, reply_to_handle, reposted) = legacy_fields(w);
            legacy_text = text;
            tv.reply_to_id = reply_to_id;
            tv.reply_to_handle = reply_to_handle;
            tv.reposted = reposted.map(Box::new);
            Some(Value::Null)
        }
        b"note_tweet" => {
            tv.text = note_tweet_text(w);
            Some(Value::Null)
        }
        b"quoted_status_result" | b"quoted_tweet_results" => {
            tv.quoted = tweet_from_results(w).map(Box::new);
            Some(Value::Null)
        }
        b"retweeted_status_result" | b"retweeted_status_results" => {
            tv.reposted = tweet_from_results(w).map(Box::new);
            Some(Value::Null)
        }
        b"tweet" => {
            // The TweetWithVisibilityResults wrapper's inner tweet.
            inner = extract_tweet(w);
            Some(Value::Null)
        }
        b"full_text" => {
            if let Some(s) = w.member_str() {
                top_text = Some(s.to_str_lossy());
            }
            Some(Value::Null)
        }
        _ => None,
    });
    if let Some(inner) = inner {
        return Some(inner);
    }
    tv.text = tv.text.or(legacy_text).or(top_text);
    Some(tv)
}

/// `content_disclosure.advertising_disclosure.is_paid_promotion`.
fn disclosure_paid(w: &mut Walker) -> Option<bool> {
    let mut paid = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"advertising_disclosure" => {
            let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                b"is_paid_promotion" => {
                    paid = w.member_bool();
                    Some(Value::Null)
                }
                _ => None,
            });
            Some(Value::Null)
        }
        _ => None,
    });
    paid
}

/// `core.user_result` (v1.5: the user itself; 12.19.1: a `{"result": user}`
/// union) or `core.user_results.result`. The object is read once and each
/// field comes from its own levels when it has one, else its `result`'s.
fn user_from_core(w: &mut Walker) -> Option<UserView> {
    let mut user = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"user_result" | b"user_results" => {
            user = Some(user_of(w));
            Some(Value::Null)
        }
        _ => None,
    });
    user
}

/// A user object, or a union around one (`{"result": user}`): handle from
/// `core.screen_name` (GraphQL), `legacy.screen_name`, or `screen_name` (v1.5);
/// relationship and withheld fields from `legacy` or `relationship_perspectives`.
fn user_of(w: &mut Walker) -> UserView {
    let Some(_depth) = Depth::enter() else {
        w.skip_value();
        return UserView::default();
    };
    let mut own = UserView::default();
    let mut core_name: Option<String> = None;
    let mut legacy_name: Option<String> = None;
    let mut top_name: Option<String> = None;
    let mut from_result: Option<UserView> = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"result" => {
            from_result = Some(user_of(w));
            Some(Value::Null)
        }
        b"rest_id" => {
            own.id = w.member_i64().filter(|id| *id > 0);
            Some(Value::Null)
        }
        b"core" => {
            let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                b"screen_name" => {
                    core_name = w.member_str().map(|s| s.to_str_lossy());
                    Some(Value::Null)
                }
                _ => None,
            });
            Some(Value::Null)
        }
        b"legacy" => {
            let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                b"screen_name" => {
                    legacy_name = w.member_str().map(|s| s.to_str_lossy());
                    Some(Value::Null)
                }
                b"following" => {
                    own.following = own.following.or(w.member_bool());
                    Some(Value::Null)
                }
                b"followed_by" => {
                    own.followed_by = own.followed_by.or(w.member_bool());
                    Some(Value::Null)
                }
                b"withheld_scope" => {
                    own.withheld = w.member_str().is_some_and(|s| s.as_bytes() == b"user");
                    Some(Value::Null)
                }
                _ => None,
            });
            Some(Value::Null)
        }
        b"relationship_perspectives" => {
            let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                b"following" => {
                    own.following = w.member_bool().or(own.following);
                    Some(Value::Null)
                }
                b"followed_by" => {
                    own.followed_by = w.member_bool().or(own.followed_by);
                    Some(Value::Null)
                }
                _ => None,
            });
            Some(Value::Null)
        }
        b"screen_name" => {
            top_name = w.member_str().map(|s| s.to_str_lossy());
            Some(Value::Null)
        }
        b"following" => {
            own.following = own.following.or(w.member_bool());
            Some(Value::Null)
        }
        b"followed_by" => {
            own.followed_by = own.followed_by.or(w.member_bool());
            Some(Value::Null)
        }
        _ => None,
    });
    own.handle = core_name.or(legacy_name).or(top_name);
    UserView::merge(own, from_result)
}

/// `CountryExceptions.norm`: trim, strip `@`, lowercase; `None` when empty.
pub fn norm_handle(handle: &str) -> Option<String> {
    let h = handle.trim();
    let h = h.strip_prefix('@').unwrap_or(h);
    (!h.is_empty()).then(|| h.to_lowercase())
}

/// The legacy object: the reply fields, the full text, and a repost's original.
fn legacy_fields(
    w: &mut Walker,
) -> (Option<String>, Option<i64>, Option<String>, Option<TweetView>) {
    let mut text = None;
    let mut reply_to_id = None;
    let mut reply_to_handle = None;
    let mut reposted = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"full_text" => {
            if let Some(s) = w.member_str() {
                text = Some(s.to_str_lossy());
            }
            Some(Value::Null)
        }
        b"in_reply_to_status_id_str" => {
            if let Some(s) = w.member_str() {
                reply_to_id = s.to_str_lossy().trim().parse::<i64>().ok();
            }
            Some(Value::Null)
        }
        b"in_reply_to_screen_name" => {
            if let Some(s) = w.member_str() {
                reply_to_handle = Some(s.to_str_lossy());
            }
            Some(Value::Null)
        }
        b"retweeted_status_result" | b"retweeted_status_results" => {
            reposted = tweet_from_results(w);
            Some(Value::Null)
        }
        _ => None,
    });
    (text, reply_to_id, reply_to_handle, reposted)
}

/// `note_tweet.note_tweet_results.result.text` (the long-post text).
fn note_tweet_text(w: &mut Walker) -> Option<String> {
    let mut text = None;
    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
        b"note_tweet_results" => {
            let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                b"result" => {
                    let _ = w.object_members(|w, key: &JStr| match key.as_bytes() {
                        b"text" => {
                            if let Some(s) = w.member_str() {
                                text = Some(s.to_str_lossy());
                            }
                            Some(Value::Null)
                        }
                        _ => None,
                    });
                    Some(Value::Null)
                }
                _ => None,
            });
            Some(Value::Null)
        }
        _ => None,
    });
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn engine_with(config: Config) -> Engine {
        Engine::new(config, None)
    }

    const HOME: &str = r#"{"data":{"home_timeline_urt":{"instructions":[
      {"type":"TimelineAddEntries","entries":[
        {"entryId":"tweet-100","content":{"entryType":"TimelineTimelineItem","itemContent":{
          "tweet_results":{"result":{"__typename":"Tweet","rest_id":"100",
            "core":{"user_results":{"result":{"core":{"screen_name":"alice"},"legacy":{"name":"Alice"}}}},
            "legacy":{"full_text":"hello world"}}}}}},
        {"entryId":"tweet-200-promoted","content":{"itemContent":{
          "promotedMetadata":{},"tweet_results":{"result":{"rest_id":"200",
            "core":{"user_results":{"result":{"core":{"screen_name":"brand"}}}},
            "legacy":{"full_text":"buy things"}}}}}},
        {"entryId":"tweet-300","content":{"itemContent":{"tweet_results":{"result":{"rest_id":"300",
            "core":{"user_results":{"result":{"legacy":{"screen_name":"bob"}}}},
            "content_disclosure":{"advertising_disclosure":{"is_paid_promotion":true}},
            "legacy":{"full_text":"sponsored by nobody"},
            "note_tweet":{"note_tweet_results":{"result":{"text":"long post\n#ad\nmore"}}}}}}}},
        {"entryId":"tweet-400","content":{"itemContent":{"tweet_results":{"result":{"rest_id":"400",
            "core":{"user_results":{"result":{"core":{"screen_name":"alice"}}}},
            "quoted_status_result":{"result":{"rest_id":"401","core":{"user_results":{"result":{"core":{"screen_name":"brand"}}}},
              "content_disclosure":{"advertising_disclosure":{"is_paid_promotion":true}},"legacy":{"full_text":"an ad quote"}}},
            "legacy":{"full_text":"look at this"}}}}}},
        {"entryId":"tweet-500","content":{"itemContent":{"tweet_results":{"result":{"rest_id":"500",
            "core":{"user_results":{"result":{"core":{"screen_name":"quotee"}}}},
            "legacy":{"in_reply_to_status_id_str":"100","full_text":"hi"}}}}}},
        {"entryId":"who-to-follow-9","content":{"itemContent":{"user_results":{"result":{"core":{"screen_name":"someone"}}}}}},
        {"entryId":"cursor-bottom-0","content":{"entryType":"TimelineTimelineCursor","value":"x"}}
      ]}}]}}"#;

    #[test]
    fn deep_nesting_is_skipped_not_overflowed() {
        let mut engine = Engine::new(crate::config::Config::initial(), None);
        let deep = "[".repeat(100_000) + &"]".repeat(100_000);
        let body = format!("{{\"instructions\":{deep},\"x\":{}}}", "{\"content\":".repeat(50_000) + "1" + &"}".repeat(50_000));
        let _ = engine.pre_parse(body.as_bytes());
    }

    #[test]
    fn open_post_is_never_hidden() {
        // 500 answers 100. With 100 hidden earlier (say on Home), 500 goes too, except on 500's own page.
        let mut engine = engine_with(Config::initial());
        engine.remember_hidden(100);
        engine.pre_parse(HOME.as_bytes());
        assert!(*engine.verdicts.get("tweet-500").unwrap());
        let mut engine = engine_with(Config::initial());
        engine.remember_hidden(100);
        engine.open_posts.insert(500);
        engine.pre_parse(HOME.as_bytes());
        assert!(!*engine.verdicts.get("tweet-500").unwrap());
        assert!(*engine.verdicts.get("tweet-300").unwrap()); // other posts on the page are still filtered
    }

    #[test]
    fn hides_ads_and_logs_promoted() {
        let mut engine = engine_with(Config::initial());
        let fx = engine.pre_parse(HOME.as_bytes());
        let v = |id: &str| *engine.verdicts.get(id).unwrap();
        assert!(!v("tweet-100"));
        assert!(v("tweet-200-promoted")); // promoted entry id
        assert!(v("tweet-300")); // paid partnership + "#ad" line
        assert!(v("tweet-400")); // quotes an ad
        assert!(!v("tweet-500")); // a reply to 100, which was not hidden
        assert!(v("who-to-follow-9"));
        assert!(!v("cursor-bottom-0"));
        assert!(fx.logs.iter().any(|l| l.reason == "Promoted"));
        assert!(fx.logs.iter().any(|l| l.reason == "Paid partnership"));
        assert!(fx.logs.iter().any(|l| l.reason == "Quoted paid partnership"));
        // The quote bookkeeping: 400 quotes 401.
        assert_eq!(engine.quoted_of(400), Some(401));
    }

    #[test]
    fn ios_quote_key_counts_too() {
        // X for iOS names the quote `quoted_tweet_results` ({"rest_id", "result"}).
        let ios = HOME.replace("\"quoted_status_result\":{\"result\"", "\"quoted_tweet_results\":{\"rest_id\":\"401\",\"result\"");
        assert!(ios.contains("quoted_tweet_results"));
        let mut engine = engine_with(Config::initial());
        let fx = engine.pre_parse(ios.as_bytes());
        assert!(*engine.verdicts.get("tweet-400").unwrap());
        assert!(fx.logs.iter().any(|l| l.reason == "Quoted paid partnership"));
        assert_eq!(engine.quoted_of(400), Some(401));
    }

    #[test]
    fn allow_list_keeps_ads() {
        let mut config = Config::initial();
        config.allow_list.insert("brand".to_string());
        let mut engine = engine_with(config);
        let fx = engine.pre_parse(HOME.as_bytes());
        assert!(!*engine.verdicts.get("tweet-200-promoted").unwrap()); // brand's ad
        assert!(!*engine.verdicts.get("tweet-400").unwrap()); // quotes brand's ad
        // tweet-300's author is bob, not on the list: still hidden.
        assert!(*engine.verdicts.get("tweet-300").unwrap());
        assert!(fx.logs.iter().any(|l| l.reason == "Paid partnership"));
        assert!(!fx.logs.iter().any(|l| l.reason == "Promoted"));
    }

    #[test]
    fn modules_evaluate_items_then_the_module_entry() {
        let body = br##"{"instructions":[{"type":"TimelineAddEntries","entries":[
          {"entryId":"conversationthread-77-3","content":{"entryType":"TimelineTimelineModule","items":[
            {"entryId":"tweet-77-1","item":{"itemContent":{"tweet_results":{"result":{
              "rest_id":"1","core":{"user_results":{"result":{"core":{"screen_name":"a"}}}},
              "legacy":{"full_text":"first"}}}}}},
            {"entryId":"tweet-77-2","item":{"itemContent":{"tweet_results":{"result":{
              "rest_id":"2","core":{"user_results":{"result":{"core":{"screen_name":"b"}}}},
              "content_disclosure":{"advertising_disclosure":{"is_paid_promotion":true}},
              "legacy":{"full_text":"an ad in a thread"}}}}}}
          ]}}]}]}"##;
        let mut engine = engine_with(Config::initial());
        let fx = engine.pre_parse(body);
        assert!(!*engine.verdicts.get("tweet-77-1").unwrap());
        assert!(*engine.verdicts.get("tweet-77-2").unwrap());
        // The module entry itself: entry-id rules only (a 3-part conversation
        // thread with hideAds).
        assert!(*engine.verdicts.get("conversationthread-77-3").unwrap());
        assert!(fx.logs.iter().any(|l| l.reason == "Paid partnership"));
    }

    #[test]
    fn posts_for_you_items_hide_the_module() {
        let body = br##"{"entries":[
          {"entryId":"tweet-88","content":{"items":[
            {"entryId":"tweet-88-tweet-9","item":{"itemContent":{"tweet_results":{"result":{
              "rest_id":"9","core":{"user_results":{"result":{"core":{"screen_name":"x"}}}},
              "legacy":{"full_text":"for you"}}}}}}
          ]}},
          {"entryId":"tweet-89","content":{"itemContent":{"tweet_results":{"result":{
            "rest_id":"10","core":{"user_results":{"result":{"core":{"screen_name":"y"}}}},
            "legacy":{"full_text":"normal"}}}}}}]}"##;
        let mut engine = engine_with(Config::initial());
        engine.pre_parse(body);
        assert!(*engine.verdicts.get("tweet-88-tweet-9").unwrap());
        assert!(*engine.verdicts.get("tweet-88").unwrap()); // the module entry
        assert!(!*engine.verdicts.get("tweet-89").unwrap());
    }

    #[test]
    fn visibility_wrapper_unwraps() {
        let body = br##"{"entries":[{"entryId":"tweet-700","content":{"itemContent":{
          "tweet_results":{"result":{"__typename":"TweetWithVisibilityResults","tweet":{
            "rest_id":"700","core":{"user_results":{"result":{"core":{"screen_name":"brand"}}}},
            "content_disclosure":{"advertising_disclosure":{"is_paid_promotion":true}},
            "legacy":{"full_text":"wrapped ad"}}}}}}}]}"##;
        let mut engine = engine_with(Config::initial());
        let fx = engine.pre_parse(body);
        assert!(*engine.verdicts.get("tweet-700").unwrap());
        assert!(fx.logs.iter().any(|l| l.reason == "Paid partnership"));
    }

    #[test]
    fn replies_to_hidden_posts() {
        let body = br##"{"entries":[
          {"entryId":"tweet-800","content":{"itemContent":{"tweet_results":{"result":{
            "rest_id":"800","core":{"user_results":{"result":{"core":{"screen_name":"bob"}}}},
            "legacy":{"full_text":"#ad"}}}}}},
          {"entryId":"tweet-801","content":{"itemContent":{"tweet_results":{"result":{
            "rest_id":"801","core":{"user_results":{"result":{"core":{"screen_name":"alice"}}}},
            "legacy":{"in_reply_to_status_id_str":"800","full_text":"a reply"}}}}}}]}"##;
        let mut engine = engine_with(Config::initial());
        engine.pre_parse(body);
        assert!(*engine.verdicts.get("tweet-800").unwrap()); // ad label
        assert!(*engine.verdicts.get("tweet-801").unwrap()); // reply to a hidden post
        assert!(engine.is_hidden(800));
    }

    #[test]
    fn country_hides_by_blocked_list_and_queues_lookups() {
        let mut config = Config::initial();
        config.blocked_countries = Countries::parse_list("Yemen");
        let mut engine = Engine::new(config, Some(open_test_db()));
        {
            let db = engine.db.as_mut().unwrap();
            db.put_from_x("yemeni", Some("Yemen"), true);
        }
        let body = br##"{"entries":[
            {"entryId":"tweet-600","content":{"itemContent":{"tweet_results":{"result":{
              "rest_id":"600","core":{"user_results":{"result":{"core":{"screen_name":"yemeni"}}}},
              "legacy":{"full_text":"from sanaa"}}}}}},
            {"entryId":"tweet-601","content":{"itemContent":{"tweet_results":{"result":{
              "rest_id":"601","core":{"user_results":{"result":{"core":{"screen_name":"other"}}}},
              "legacy":{"full_text":"unknown author"}}}}}}]}"##;
        let fx = engine.pre_parse(body);
        assert!(*engine.verdicts.get("tweet-600").unwrap());
        assert!(!*engine.verdicts.get("tweet-601").unwrap());
        assert!(fx.logs.iter().any(|l| l.reason == "Account based in Yemen"));
        assert!(fx.lookups.contains(&"other".to_string()));
    }

    #[test]
    fn non_timeline_responses_are_cheap_noops() {
        let mut engine = engine_with(Config::initial());
        let fx = engine.pre_parse(br#"{"data":{"user":{"core":{"screen_name":"x"}}}}"#);
        assert!(fx.logs.is_empty() && fx.lookups.is_empty());
        assert!(engine.verdicts.is_empty());
    }

    fn open_test_db() -> crate::country_db::CountryDb {
        let dir = std::env::temp_dir().join(format!("piko-engine-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        crate::country_db::CountryDb::open(dir.join("c.db").to_str().unwrap()).unwrap()
    }
}

#[cfg(test)]
mod real_response_tests {
    use super::*;
    use crate::config::{parse_allow_list, Config};

    // A real /2/timeline/home.json response from the headless rig (the
    // 2026-11-12 capture), trimmed to one normal post (author @lodzy_), one
    // promoted post and a cursor, and a real search module.
    const HOME: &[u8] = include_bytes!("../tests/legacy-home.json");
    const MODULE: &[u8] = include_bytes!("../tests/legacy-module.json");
    const HANDLE: &str = "lodzy_";

    #[test]
    fn real_legacy_home_extracts_the_author() {
        // The username extraction is the load-bearing part: the legacy
        // timeline nests content.content.tweetResult and wraps the user in
        // core.user_result.result. The allow list proves it read the handle.
        let mut config = Config::initial();
        config.allow_list = parse_allow_list(HANDLE);
        let mut engine = Engine::new(config, None);
        engine.pre_parse(HOME);

        // Find the normal tweet's entry id.
        let entries = entry_ids(HOME);
        let normal = entries.iter().find(|id| id.starts_with("tweet-")).unwrap().clone();
        let promoted = entries.iter().find(|id| id.contains("promoted")).unwrap().clone();

        // hideAds is on and the promoted entry id says "promoted": hidden
        // unless the author is allowed — @lodzy_ is, the promoted one is not.
        assert!(!*engine.verdicts.get(&normal).unwrap());
        assert!(*engine.verdicts.get(&promoted).unwrap());
        // Without the allow list the promoted entry would hide either way; the
        // normal one must stay visible regardless.
        let mut engine2 = Engine::new(Config::initial(), None);
        engine2.pre_parse(HOME);
        assert!(!*engine2.verdicts.get(&normal).unwrap());
        assert!(*engine2.verdicts.get(&promoted).unwrap());
        // The cursor entry gets a verdict too (keep).
        let cursor = entries.iter().find(|id| id.starts_with("cursor")).unwrap();
        assert!(!*engine2.verdicts.get(cursor).unwrap());
    }

    #[test]
    fn real_legacy_module_items_are_evaluated() {
        let mut engine = Engine::new(Config::initial(), None);
        engine.pre_parse(MODULE);
        // The module entry and every item got a verdict.
        let entries = entry_ids(MODULE);
        assert!(entries.iter().any(|id| id.contains("conversation")));
        assert!(entries.len() >= 3);
        for id in &entries {
            assert!(engine.verdicts.contains_key(id), "no verdict for {id}");
        }
    }

    /// Every "entryId" string value in a response, in order.
    fn entry_ids(body: &[u8]) -> Vec<String> {
        use crate::scanner::Walker;
        let mut ids = Vec::new();
        let mut w = Walker::new(body);
        collect(&mut w, &mut ids);
        ids
    }

    fn collect<'a>(w: &mut Walker<'a>, ids: &mut Vec<String>) -> Option<()> {
        match w.peek()? {
            b'{' => {
                w.pos += 1;
                w.object_members(|w, key| {
                    if matches!(key.as_bytes(), b"entryId" | b"entry_id") {
                        if let Some(s) = w.member_str() {
                            ids.push(s.to_str_lossy());
                        }
                        Some(Value::Null)
                    } else {
                        // Descend into containers, skip scalars.
                        match w.peek() {
                            Some(b'{') | Some(b'[') => {
                                collect(w, ids);
                            }
                            _ => {
                                w.skip_value();
                            }
                        }
                        Some(Value::Null)
                    }
                });
                Some(())
            }
            b'[' => {
                w.pos += 1;
                w.array_items(|w| {
                    collect(w, ids);
                    Some(())
                });
                Some(())
            }
            _ => {
                w.skip_value();
                Some(())
            }
        }
    }
}
