//! A deleted post's page (Android's DeletedQuotes.pageState + DeletedPostCard), for X for iOS's conversation answers.
//!
//! X answers a deleted post's page with the post's entry and no post in it (`tweet_results` holds only `rest_id`). X
//! draws its own "deleted" page then, unless it still has the post in its store (it was on a timeline you saw): then
//! it shows the post as it was and nothing else, so the app draws the line under it (`deletedPage` effect). A post
//! deleted from this app counts as well. X also leaves a post's entry out of some answers for posts that exist, so a
//! missing entry alone says nothing.

use serde_json::Value;

use crate::engine::Engine;

fn entry_id(e: &Value) -> Option<&str> {
    e.get("entry_id").or_else(|| e.get("entryId")).and_then(Value::as_str)
}

/// The `tweet_results` of an entry.
fn results_of(entry: &Value) -> Option<&Value> {
    let content = entry.get("content")?;
    content.get("itemContent").or_else(|| content.get("content"))?.get("tweet_results")
}

/// `DeleteTweet` succeeded: the post (its id in the request) is gone.
pub fn note_delete(engine: &mut Engine, variables: Option<&str>, body: &[u8]) {
    let Some(vars) = variables.and_then(|v| serde_json::from_str::<Value>(v).ok()) else { return };
    let Some(id) = vars.get("tweet_id").and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64())) else {
        return;
    };
    let Ok(answer) = serde_json::from_slice::<Value>(body) else { return };
    if answer.get("errors").is_some() || answer.pointer("/data/delete_tweet").is_none() {
        return;
    }
    engine.add_deleted(id);
}

/// A conversation answer for `focal` (not a page of more replies): true when the post is known deleted (X says so in
/// this answer, or it was deleted from this app) and the answer does not show it.
pub fn conversation(engine: &mut Engine, focal: i64, body: &[u8]) -> bool {
    if !engine.config.deleted_quotes {
        return false;
    }
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return false };
    let Some(data) = v.get("data").and_then(Value::as_object) else {
        return false; // an error answer
    };
    let key = format!("tweet-{focal}");
    let (mut shown, mut gone) = (false, false);
    for timeline in data.values() {
        for ins in timeline.get("instructions").and_then(Value::as_array).into_iter().flatten() {
            for e in ins.get("entries").and_then(Value::as_array).into_iter().flatten() {
                if entry_id(e) != Some(key.as_str()) {
                    continue;
                }
                match results_of(e).and_then(Value::as_object) {
                    Some(r) if r.get("result").is_none_or(Value::is_null) => gone = true,
                    Some(_) => shown = true,
                    None => {}
                }
            }
        }
    }
    if shown {
        return false;
    }
    if gone {
        engine.add_deleted(focal);
        return true;
    }
    engine.is_deleted(focal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const SHOWN: &str = r#"{"data":{"threaded_conversation_with_injections_v2":{"instructions":[
      {"__typename":"TimelineClearCache"},
      {"__typename":"TimelineAddEntries","entries":[
        {"entry_id":"tweet-7","content":{"__typename":"TimelineTimelineItem","content":{"__typename":"TimelineTweet",
          "tweet_results":{"rest_id":"7","result":{"__typename":"Tweet","rest_id":"7","legacy":{"full_text":"here"}}}}}},
        {"entry_id":"cursor-bottom-1","content":{"__typename":"TimelineTimelineCursor"}}]}]}}}"#;
    // X's answer for a deleted post (X for iOS 12.50).
    const GONE: &str = r#"{"data":{"threaded_conversation_with_injections_v2":{"id":"RankedRepliesProduct-Timeline","instructions":[
      {"__typename":"TimelineClearCache"},
      {"__typename":"TimelineAddEntries","entries":[
        {"content":{"__typename":"TimelineTimelineItem","client_event_info":{"component":"tweet","element":"tweet"},
          "content":{"__typename":"TimelineTweet","timeline_tweet_display_type":"Tweet","tweet_results":{"rest_id":"7"}}},
         "entry_id":"tweet-7","sort_index":"2"},
        {"content":{"__typename":"TimelineTimelineCursor","cursor_type":"Bottom","value":"x"},"entry_id":"cursor-bottom-1","sort_index":"1"}]},
      {"__typename":"TimelineTerminateTimeline","direction":"Top"},{"__typename":"TimelineTerminateTimeline","direction":"Bottom"}]}}}"#;
    // Replies without the post's entry: X sends these for posts that exist too.
    const LEFT_OUT: &str = r#"{"data":{"threaded_conversation_with_injections_v2":{"instructions":[
      {"__typename":"TimelineClearCache"},
      {"__typename":"TimelineAddEntries","entries":[
        {"entry_id":"conversationthread-8","content":{"__typename":"TimelineTimelineModule","items":[]}}]}]}}}"#;

    fn engine() -> Engine {
        let mut c = Config::initial();
        c.deleted_quotes = true;
        Engine::new(c, None)
    }

    #[test]
    fn xs_deleted_answer_is_deleted() {
        let mut e = engine();
        assert!(!conversation(&mut e, 7, SHOWN.as_bytes()));
        assert!(conversation(&mut e, 7, GONE.as_bytes()));
        assert!(e.is_deleted(7));
        assert!(conversation(&mut e, 7, LEFT_OUT.as_bytes())); // known deleted now
    }

    #[test]
    fn post_left_out_is_not_deleted() {
        let mut e = engine();
        assert!(!conversation(&mut e, 7, SHOWN.as_bytes()));
        assert!(!conversation(&mut e, 7, LEFT_OUT.as_bytes()));
        assert!(!conversation(&mut e, 7, br#"{"errors":[{"message":"x"}]}"#));
    }

    #[test]
    fn deleted_here_is_deleted() {
        let mut e = engine();
        note_delete(&mut e, Some(r#"{"tweet_id":"9"}"#), br#"{"data":{"delete_tweet":{"tweet_results":{}}}}"#);
        assert!(conversation(&mut e, 9, LEFT_OUT.as_bytes()));
        let mut off = Engine::new(Config::initial(), None);
        assert!(!conversation(&mut off, 7, GONE.as_bytes())); // setting off
    }
}
