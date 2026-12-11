//! The settings the engine needs, pushed from the extension as one JSON object
//! whenever a preference changes. The Java side computes the effective values
//! exactly as its static blocks did (`Pref.X() && SettingsStatus.X`), so the
//! Rust core never reads preferences itself.

use std::collections::HashSet;

use crate::countries::Countries;
use crate::muted::MutedWords;
use crate::scanner::{JStr, Walker};

/// Mirror of the extension's settings, as far as decisions go.
/// `Settings.COUNTRY_BLOCKED`'s default (Java: Settings.java).
pub const DEFAULT_BLOCKED: &str = "India, Israel, Yemen, South Asia, West Asia, Africa";

#[derive(Debug, Clone)]
pub struct Config {
    // TimelineEntry.isEntryIdRemove
    pub hide_ads: bool,
    pub hide_wtf: bool,
    pub hide_cts: bool,
    pub hide_ctj: bool,
    pub hide_detailed_posts: bool,
    pub hide_rbmk: bool,
    pub hide_pinned_posts: bool,
    pub hide_premium_prompt: bool,
    pub hide_top_people_search: bool,
    pub hide_todays_news: bool,
    pub hide_explore_trends: bool,
    pub hide_explore_posts_for_you: bool,
    // SponsoredPosts
    pub hide_paid_partnership: bool,
    pub hide_ad_label: bool,
    pub allow_list: HashSet<String>,
    // CountryFilter
    pub country_block_enabled: bool,
    pub blocked_countries: Vec<String>,
    pub show_flags: bool,
    // MuteFeatures
    pub hide_replies_to_hidden: bool,
    pub muted_quotes: HashSet<i64>,
    /// "Hide threads started by someone you don't follow" (home timeline).
    pub hide_unfollowed_threads: bool,
    /// Rows of accounts withheld in your country left out of lists.
    pub hide_withheld: bool,
    /// The country filter leaves accounts that follow you alone.
    pub country_allow_followers: bool,
    /// The country filter's "Always show" list (normalized handles).
    pub country_allowed: HashSet<String>,
    pub muted_words: MutedWords,
    /// Posts muted with the "Mute" menu, hidden whatever their text.
    pub muted_ids: HashSet<i64>,
    /// Your own account id (0 when not known): your posts always count as followed.
    pub me: i64,
    // TweetInfo (Android: on X's parsed post; iOS: the same fields in the response)
    /// Community notes left out of posts (`birdwatch_pivot`).
    pub hide_comm_notes: bool,
    /// The "Promote" button left out of your posts (`quick_promote_eligibility`).
    pub hide_promote_button: bool,
    /// Community role badges (Admin, Moderator…) left off posts: the relationship's role
    /// becomes NonMember (Android: HideCommunityBadge on X's parsed relationship).
    pub hide_comm_badge: bool,
    /// The "hidden replies" entry of a post page left out (`hasModeratedReplies` false;
    /// Android: HideHiddenRepliesPatch on X's parsed timeline item).
    pub hide_hidden_replies: bool,
    /// Explore tabs left out, by X's tab id (for_you, trending, news, sports, entertainment, fun).
    /// Android hides them in X's parsed tab list (Customise.exploretabs), so only iOS sends it.
    pub explore_tabs_hidden: HashSet<String>,
    /// Search type-ahead sections left out (users, topics, events, lists, ordered_section).
    /// Android empties them in X's parsed response (Customise.typeAheadResponse); only iOS sends it.
    pub typeahead_hidden: HashSet<String>,
    /// DELETED_QUOTES: a post whose quoted post X left out gets a quote box with this line.
    pub deleted_quotes: bool,
    pub deleted_quote_text: String,
    /// TIMELINE_UNSHORT_URL: a link shows its full address, not X's shortened text (Android's Urls.unshort,
    /// done on X's parsed entity; only the iOS response pass reads it here).
    pub unshort_url: bool,
    /// TIMELINE_ENABLE_VID_FORCE_HD: a video plays its highest-bitrate mp4 (Android's TimelineEntry.timelineVideos,
    /// done on the player's variant list; only the iOS response pass reads it here).
    pub force_hd: bool,
}

impl Config {
    /// The extension's own defaults, so the core behaves before the first
    /// config push arrives (the push follows immediately after startup).
    pub fn initial() -> Config {
        Config {
            hide_ads: true,
            hide_wtf: true,
            hide_cts: true,
            hide_ctj: true,
            hide_detailed_posts: true,
            hide_rbmk: true,
            hide_pinned_posts: true,
            hide_premium_prompt: true,
            hide_top_people_search: false,
            hide_todays_news: true,
            hide_explore_trends: true,
            hide_explore_posts_for_you: true,
            hide_paid_partnership: true,
            hide_ad_label: true,
            allow_list: HashSet::new(),
            country_block_enabled: true,
            blocked_countries: Countries::parse_list(DEFAULT_BLOCKED),
            show_flags: true,
            hide_replies_to_hidden: true,
            muted_quotes: HashSet::new(),
            hide_unfollowed_threads: true,
            hide_withheld: true,
            country_allow_followers: true,
            country_allowed: HashSet::new(),
            muted_words: MutedWords::default(),
            muted_ids: HashSet::new(),
            me: 0,
            hide_comm_notes: false,
            hide_promote_button: false,
            hide_comm_badge: false,
            hide_hidden_replies: false,
            explore_tabs_hidden: HashSet::new(),
            typeahead_hidden: HashSet::new(),
            deleted_quotes: false,
            deleted_quote_text: "This Tweet has been deleted.".into(),
            unshort_url: false,
            force_hd: false,
        }
    }

    /// Parses the config JSON the extension sends over `{"key": value, ...}`.
    /// Unknown keys and wrong types leave the current value alone.
    pub fn overlay(&self, json: &[u8]) -> Config {
        let mut c = self.clone();
        let mut w = Walker::new(json);
        let _ = w.value(
            |w: &mut Walker| {
                let _ = w.object_members(|w, key: &JStr| {
                    let consumed = match key.as_bytes() {
                        b"hideAds" => {
                            c.hide_ads = w.member_bool().unwrap_or(c.hide_ads);
                            true
                        }
                        b"hideWTF" => {
                            c.hide_wtf = w.member_bool().unwrap_or(c.hide_wtf);
                            true
                        }
                        b"hideCTS" => {
                            c.hide_cts = w.member_bool().unwrap_or(c.hide_cts);
                            true
                        }
                        b"hideCTJ" => {
                            c.hide_ctj = w.member_bool().unwrap_or(c.hide_ctj);
                            true
                        }
                        b"hideDetailedPosts" => {
                            c.hide_detailed_posts = w.member_bool().unwrap_or(c.hide_detailed_posts);
                            true
                        }
                        b"hideRBMK" => {
                            c.hide_rbmk = w.member_bool().unwrap_or(c.hide_rbmk);
                            true
                        }
                        b"hidePinnedPosts" => {
                            c.hide_pinned_posts = w.member_bool().unwrap_or(c.hide_pinned_posts);
                            true
                        }
                        b"hidePremiumPrompt" => {
                            c.hide_premium_prompt = w.member_bool().unwrap_or(c.hide_premium_prompt);
                            true
                        }
                        b"hideTopPeopleSearch" => {
                            c.hide_top_people_search =
                                w.member_bool().unwrap_or(c.hide_top_people_search);
                            true
                        }
                        b"hideTodaysNews" => {
                            c.hide_todays_news = w.member_bool().unwrap_or(c.hide_todays_news);
                            true
                        }
                        b"hideExploreTrends" => {
                            c.hide_explore_trends = w.member_bool().unwrap_or(c.hide_explore_trends);
                            true
                        }
                        b"hideExplorePostsForYou" => {
                            c.hide_explore_posts_for_you =
                                w.member_bool().unwrap_or(c.hide_explore_posts_for_you);
                            true
                        }
                        b"hidePaidPartnership" => {
                            c.hide_paid_partnership =
                                w.member_bool().unwrap_or(c.hide_paid_partnership);
                            true
                        }
                        b"hideAdLabel" => {
                            c.hide_ad_label = w.member_bool().unwrap_or(c.hide_ad_label);
                            true
                        }
                        b"allowAds" => {
                            if let Some(s) = w.member_str() {
                                c.allow_list = parse_allow_list(&s.to_str_lossy());
                            }
                            true
                        }
                        b"countryBlockEnabled" => {
                            c.country_block_enabled =
                                w.member_bool().unwrap_or(c.country_block_enabled);
                            true
                        }
                        b"blockedCountries" => {
                            if let Some(s) = w.member_str() {
                                c.blocked_countries = Countries::parse_list(&s.to_str_lossy());
                            }
                            true
                        }
                        b"showFlags" => {
                            c.show_flags = w.member_bool().unwrap_or(c.show_flags);
                            true
                        }
                        b"hideRepliesToHidden" => {
                            c.hide_replies_to_hidden =
                                w.member_bool().unwrap_or(c.hide_replies_to_hidden);
                            true
                        }
                        b"hideUnfollowedThreads" => {
                            c.hide_unfollowed_threads = w.member_bool().unwrap_or(c.hide_unfollowed_threads);
                            true
                        }
                        b"hideCommNotes" => {
                            c.hide_comm_notes = w.member_bool().unwrap_or(c.hide_comm_notes);
                            true
                        }
                        b"hidePromoteButton" => {
                            c.hide_promote_button = w.member_bool().unwrap_or(c.hide_promote_button);
                            true
                        }
                        b"hideCommBadge" => {
                            c.hide_comm_badge = w.member_bool().unwrap_or(c.hide_comm_badge);
                            true
                        }
                        b"deletedQuotes" => {
                            c.deleted_quotes = w.member_bool().unwrap_or(c.deleted_quotes);
                            true
                        }
                        b"unshortUrl" => {
                            c.unshort_url = w.member_bool().unwrap_or(c.unshort_url);
                            true
                        }
                        b"forceHd" => {
                            c.force_hd = w.member_bool().unwrap_or(c.force_hd);
                            true
                        }
                        b"deletedQuoteText" => {
                            if let Some(t) = w.member_str() {
                                let t = t.to_str_lossy();
                                if !t.is_empty() {
                                    c.deleted_quote_text = t;
                                }
                            }
                            true
                        }
                        b"hideHiddenReplies" => {
                            c.hide_hidden_replies = w.member_bool().unwrap_or(c.hide_hidden_replies);
                            true
                        }
                        b"hideWithheld" => {
                            c.hide_withheld = w.member_bool().unwrap_or(c.hide_withheld);
                            true
                        }
                        b"countryAllowFollowers" => {
                            c.country_allow_followers = w.member_bool().unwrap_or(c.country_allow_followers);
                            true
                        }
                        b"countryAllowed" => {
                            if let Some(s) = w.member_str() {
                                c.country_allowed = parse_handle_list(&s.to_str_lossy());
                            }
                            true
                        }
                        b"mutedWords" => {
                            if let Some(s) = w.member_str() {
                                let raw = s.to_str_lossy();
                                if raw != c.muted_words.raw() {
                                    c.muted_words = MutedWords::parse(&raw);
                                }
                            }
                            true
                        }
                        b"mutedIds" => {
                            if let Some(s) = w.member_str() {
                                c.muted_ids = parse_muted_quotes(&s.to_str_lossy());
                            }
                            true
                        }
                        b"exploreTabsHidden" => {
                            if let Some(s) = w.member_str() {
                                c.explore_tabs_hidden = s
                                    .to_str_lossy()
                                    .split(',')
                                    .map(|t| t.trim().to_string())
                                    .filter(|t| !t.is_empty())
                                    .collect();
                            }
                            true
                        }
                        b"typeaheadHidden" => {
                            if let Some(s) = w.member_str() {
                                c.typeahead_hidden = s
                                    .to_str_lossy()
                                    .split(',')
                                    .map(|t| t.trim().to_string())
                                    .filter(|t| !t.is_empty())
                                    .collect();
                            }
                            true
                        }
                        b"me" => {
                            c.me = w.member_i64().unwrap_or(c.me);
                            true
                        }
                        b"mutedQuotes" => {
                            if let Some(s) = w.member_str() {
                                c.muted_quotes = parse_muted_quotes(&s.to_str_lossy());
                            }
                            true
                        }
                        _ => false,
                    };
                    if consumed {
                        Some(crate::scanner::Value::Null)
                    } else {
                        None
                    }
                });
                Some(crate::scanner::Value::Object)
            },
            |_| None,
        );
        c
    }
}

/// Mirrors `SponsoredPosts.parseAllowList`: split on commas, trim, strip a
/// leading `@`, lowercase, drop empties.
pub fn parse_allow_list(raw: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for handle in raw.split(',') {
        let handle = handle.trim();
        let handle = handle.strip_prefix('@').unwrap_or(handle).to_lowercase();
        if !handle.is_empty() {
            set.insert(handle);
        }
    }
    set
}

/// Mirrors `CountryExceptions.allowed`: split on commas and spaces, strip a leading `@`, lowercase.
pub fn parse_handle_list(raw: &str) -> HashSet<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|h| {
            let h = h.strip_prefix('@').unwrap_or(h).to_lowercase();
            (!h.is_empty()).then_some(h)
        })
        .collect()
}

/// Mirrors `MuteFeatures.mutedQuotes`: split on commas, trim, parse as Long.
pub fn parse_muted_quotes(raw: &str) -> HashSet<i64> {
    let mut set = HashSet::new();
    for s in raw.split(',') {
        if let Ok(id) = s.trim().parse::<i64>() {
            set.insert(id);
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlays_config() {
        let json = r#"{"hideAds":false,"allowAds":"@A, b","blockedCountries":"Israel, 🇻🇦","mutedQuotes":"123, 456"}"#;
        let c = Config::initial().overlay(json.as_bytes());
        assert!(!c.hide_ads);
        assert!(c.hide_wtf); // untouched
        assert!(c.allow_list.contains("a") && c.allow_list.contains("b"));
        assert_eq!(c.blocked_countries, Countries::parse_list("Israel, 🇻🇦"));
        assert!(c.muted_quotes.contains(&123) && c.muted_quotes.contains(&456));
    }
}
