/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.morphe.extension.twitter.patches;

import static app.morphe.extension.shared.StringRef.str;

import android.view.Menu;
import android.view.MenuItem;

import java.lang.reflect.Field;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;
import java.util.regex.Pattern;

import app.morphe.extension.crimera.PikoUtils;
import app.morphe.extension.shared.Utils;
import app.morphe.extension.twitter.Pref;
import app.morphe.extension.twitter.entity.Tweet;
import app.morphe.extension.twitter.entity.TwitterUser;
import app.morphe.extension.twitter.settings.SettingsStatus;

/**
 * Hides posts that are ads without being "promoted" timeline entries (paid partnerships and
 * posts that label themselves as ads), and keeps an allow-list of accounts whose ads stay visible.
 *
 * <p>Timeline entries are parsed on a single thread, and every post an entry carries is parsed
 * inside it. Parse depth tells the entry's own post (depth 0) apart from the posts nested in it
 * (depth 1: a quoted post, or the original of a repost; depth 2: the post that original quotes).
 *
 * <p>A post that quotes an ad is hidden too, since X shows the quoted ad in full inside it.
 */
@SuppressWarnings("unused")
public class SponsoredPosts {
    private static final boolean hidePaidPartnership, hideAdLabel;

    // A line that is nothing but an ad label, e.g. "Ad", "#ad", "(إعلان)". The decoration around
    // the word must be a non-letter in any script, so a sentence that merely contains the word is
    // never matched.
    private static final Pattern AD_LABEL = Pattern.compile(
            "^[^\\p{L}\\p{N}_]*(?:ad|promoted|إعلان)[^\\p{L}\\p{N}_]*$",
            Pattern.CASE_INSENSITIVE | Pattern.UNICODE_CASE
    );

    /** Menu item id of "Allow ads from account" in the profile overflow menu ("piko"). */
    public static final int PROFILE_MENU_ITEM_ID = 0x70696b6f;
    private static final int PROFILE_ALWAYS_SHOW_ID = 0x70696b70;

    private static final class ParseState {
        int depth;
        Object outer;
        Object child;
        Object grandchild;
        Object quoted;
    }

    private static final ThreadLocal<ParseState> parseState = new ThreadLocal<ParseState>() {
        @Override
        protected ParseState initialValue() {
            return new ParseState();
        }
    };

    private static String allowListRaw = null;
    private static Set<String> allowList = new LinkedHashSet<>();

    static {
        hidePaidPartnership = (Pref.hidePaidPartnership() && SettingsStatus.hideSponsoredPosts);
        hideAdLabel = (Pref.hideAdLabel() && SettingsStatus.hideSponsoredPosts);
    }

    // Obfuscated JSON model field names. Each placeholder is replaced during patching with the
    // field X's own JSON mapper assigns for that key.
    private static String contentDisclosureField() { return "content_disclosure"; }
    private static String advertisingDisclosureField() { return "advertising_disclosure"; }
    private static String isPaidPromotionField() { return "is_paid_promotion"; }
    private static String coreField() { return "core"; }
    // X's own queries use user_result (the user model itself); user_results wraps it in "result".
    private static String userResultField() { return "user_result"; }
    private static String userResultsField() { return "user_results"; }
    private static String userResultsResultField() { return "result"; }
    private static String legacyField() { return "legacy"; }
    private static String fullTextField() { return "full_text"; }
    private static String quotedResultField() { return "quoted_status_result"; }
    private static String restIdField() { return "rest_id"; }
    private static String inReplyToStatusIdField() { return "in_reply_to_status_id_str"; }
    private static String inReplyToScreenNameField() { return "in_reply_to_screen_name"; }
    private static String retweetedResultField() { return "retweeted_status_result"; }
    // Long posts: NoteTweetData -> NoteTweetResults -> NoteTweetAvailableResult -> NoteTweet.text
    private static String noteTweetField() { return "note_tweet"; }
    private static String noteTweetResultsField() { return "noteTweetResults"; }
    private static String noteTweetResultField() { return "result"; }
    private static String availableNoteTweetField() { return "noteTweet"; }
    private static String noteTweetTextField() { return "text"; }

    // region Parse hooks

    /** Called when a timeline entry or module item starts parsing. */
    public static void onEntryParseStart() {
        ParseState state = parseState.get();
        state.depth = 0;
        state.outer = null;
        state.child = null;
        state.grandchild = null;
        state.quoted = null;
    }

    /** Called when the JSON mapper starts parsing a post. */
    public static void onTweetParseStart() {
        ParseState state = parseState.get();
        if (state.depth == 0) {
            state.child = null;
            state.grandchild = null;
        } else if (state.depth == 1) {
            state.grandchild = null;
        }
        state.depth++;
    }

    /** Called with every post the JSON mapper finishes parsing. */
    public static void onTweetParsed(Object jsonApiTweet) {
        ParseState state = parseState.get();
        if (state.depth > 0) state.depth--;
        if (jsonApiTweet == null) return;
        if (state.depth == 0) {
            state.outer = jsonApiTweet;
            // A post page's own post can come in its own answer (X Chat's shared posts do), not as a
            // timeline entry: its authors are noted here too.
            if (MutedWords.anyOpen()) noteOpen(jsonApiTweet, state.child);
        } else if (state.depth == 1) state.child = jsonApiTweet;
        else if (state.depth == 2) state.grandchild = jsonApiTweet;
    }

    private static void noteOpen(Object tweet, Object nested) {
        try {
            Long id = getId(tweet);
            if (!MutedWords.isOpenPost(id)) return;
            app.morphe.extension.twitter.patches.country.CountryExceptions.openPostAuthors(id, getUsername(tweet),
                    nested == null ? null : getUsername(nested));
        } catch (Throwable t) {
            PikoUtils.logger(t);
        }
    }

    /**
     * Returns the post the entry that is finishing parsing shows, and forgets it. For a repost
     * that is the original post, since the repost wrapper carries no ad metadata of its own.
     * The post it quotes, if any, is kept for {@link #shouldHide(Object)}.
     */
    public static Object takeEntryTweet() {
        ParseState state = parseState.get();
        Object tweet = state.outer;
        Object child = state.child;
        Object grandchild = state.grandchild;
        state.outer = null;
        state.child = null;
        state.grandchild = null;
        state.quoted = null;
        if (tweet == null || child == null) return tweet;
        try {
            if (getField(tweet, quotedResultField()) != null) {
                state.quoted = child;
                return tweet;
            }
            boolean isRepost = getField(getField(tweet, legacyField()), retweetedResultField()) != null;
            // With no quote on the wrapper, the only nested post is the reposted original,
            // and a post nested in that is the post the original quotes.
            if (isRepost) {
                if (grandchild != null && getField(child, quotedResultField()) != null) state.quoted = grandchild;
                return child;
            }
        } catch (Exception ex) {
            PikoUtils.logger(ex);
        }
        return tweet;
    }

    // endregion

    /**
     * The entry's post ({@link #takeEntryTweet()} just returned it) is the post whose page is open:
     * its author, and the author of the post it quotes, are never hidden on that page. The rows are
     * drawn after this, so no rule that goes by author can hide the post its page was opened for.
     */
    public static void noteIfOpen(Object tweet) {
        if (tweet == null) return;
        try {
            Long id = getId(tweet);
            if (!MutedWords.isOpenPost(id)) return;
            Object quoted = parseState.get().quoted;
            app.morphe.extension.twitter.patches.country.CountryExceptions.openPostAuthors(id, getUsername(tweet),
                    quoted == null ? null : getUsername(quoted));
        } catch (Throwable t) {
            PikoUtils.logger(t);
        }
    }

    /**
     * Whether a post should be removed from the timeline: it is an ad, or it quotes one (the post
     * {@link #takeEntryTweet()} just returned). Ads from allowed accounts are kept.
     */
    public static boolean shouldHide(Object jsonApiTweet) {
        ParseState state = parseState.get();
        Object quoted = state.quoted;
        state.quoted = null;
        if (jsonApiTweet == null) return false;
        try {
            noteAuthor(jsonApiTweet);
            if (quoted != null) noteAuthor(quoted);
            // Nothing you bookmarked is hidden in your bookmarks.
            if (app.morphe.extension.twitter.patches.country.CountryExceptions.onBookmarks()) return false;
            String reason = (hidePaidPartnership || hideAdLabel) ? adReason(jsonApiTweet) : null;
            if (reason == null) reason = app.morphe.extension.twitter.patches.country.CountryFilter.hideReason(getUsername(jsonApiTweet));
            if (reason == null && quoted != null) {
                reason = (hidePaidPartnership || hideAdLabel) ? adReason(quoted) : null;
                if (reason == null) reason = app.morphe.extension.twitter.patches.country.CountryFilter.hideReason(getUsername(quoted));
                if (reason != null) reason = "Quoted " + Character.toLowerCase(reason.charAt(0)) + reason.substring(1);
            }
            Long id = getId(jsonApiTweet);
            Long quotedId = quoted == null ? null : getId(quoted);
            if (id != null && quotedId != null) MuteFeatures.rememberQuote(id, quotedId);
            if (reason == null && quotedId != null && MuteFeatures.isQuoteMuted(quotedId)) reason = "Quote of a muted post";
            // An account's replies are shown on its own profile, whoever they answer.
            if (reason == null && !app.morphe.extension.twitter.patches.country.CountryExceptions.ownProfile(getUsername(jsonApiTweet), null)) {
                reason = replyReason(jsonApiTweet);
            }
            if (reason == null && MutedWords.active()) {
                reason = MutedWords.reasonFor(getText(jsonApiTweet), id);
                if (reason == null && quoted != null) {
                    String q = MutedWords.reasonFor(getText(quoted), quotedId);
                    if (q != null) reason = "Quote: " + q;
                }
            }
            if (reason == null) reason = lgbtReason(jsonApiTweet, quoted, id);
            if (reason != null) {
                if (id != null) MuteFeatures.rememberHidden(id);
                logHidden(reason, jsonApiTweet);
                return true;
            }
        } catch (Exception ex) {
            PikoUtils.logger(ex);
        }
        return false;
    }

    private static String lgbtReason(Object tweet, Object quoted, Long id) throws Exception {
        if (!LgbtFilter.on() || MutedWords.isOpenPost(id)) return null;
        String reason = LgbtFilter.reasonFor(getText(tweet), getAuthor(tweet));
        if (reason == null && quoted != null) {
            String q = LgbtFilter.reasonFor(getText(quoted), getAuthor(quoted));
            if (q != null) reason = "Quote: " + q;
        }
        return reason;
    }

    /**
     * For an entry the Rust core keeps ({@link #takeEntryTweet()} just returned its post): the
     * rules the core does not know (the LGBT filter) decide too.
     */
    public static boolean hidesAfterCore(Object tweet) {
        Object quoted = parseState.get().quoted;
        if (tweet == null || !LgbtFilter.on()) return false;
        try {
            if (app.morphe.extension.twitter.patches.country.CountryExceptions.onBookmarks()) return false;
            Long id = getId(tweet);
            String reason = lgbtReason(tweet, quoted, id);
            if (reason == null) return false;
            if (id != null) MuteFeatures.rememberHidden(id);
            logHidden(reason, tweet);
            return true;
        } catch (Throwable t) {
            PikoUtils.logger(t);
            return false;
        }
    }

    /** The author, with whether they follow you (X sends it with every user), for the country filter's exceptions. */
    private static void noteAuthor(Object tweet) {
        try {
            Object author = getAuthor(tweet);
            if (author == null) return;
            TwitterUser user = new TwitterUser(author);
            app.morphe.extension.twitter.patches.country.CountryExceptions.noteAuthor(user.getUsername(), user.getId(), user.getFriendship());
        } catch (Throwable ignored) {
        }
    }

    private static Long getId(Object tweet) {
        try {
            Object id = getField(tweet, restIdField());
            return id instanceof Long && (Long) id > 0 ? (Long) id : null;
        } catch (Exception ex) {
            return null;
        }
    }

    /**
     * Replies to hidden posts go too (Control Panel for Twitter's "hide replies to hidden posts"):
     * a reply to a post hidden here, or to an account based in a blocked country.
     */
    private static String replyReason(Object tweet) throws Exception {
        if (!MuteFeatures.hideRepliesToHidden()) return null;
        Object legacy = getField(tweet, legacyField());
        Object parentId = getField(legacy, inReplyToStatusIdField());
        if (parentId instanceof Long && MuteFeatures.isHidden((Long) parentId)) return "Reply to a hidden post";
        Object parentHandle = getField(legacy, inReplyToScreenNameField());
        if (parentHandle instanceof String && !isAdAllowedHandle((String) parentHandle)) {
            String why = app.morphe.extension.twitter.patches.country.CountryFilter.hideReason((String) parentHandle);
            if (why != null) return "Reply to @" + parentHandle + " (" + why + ")";
        }
        return null;
    }

    private static boolean isAdAllowedHandle(String handle) {
        return getAllowList().contains(handle.toLowerCase());
    }

    /** "Paid partnership" or "Ad label" when the post is an ad that should be hidden, else null. */
    private static String adReason(Object tweet) throws Exception {
        if (isAdAllowed(tweet)) return null;
        if (hidePaidPartnership && isPaidPartnership(tweet)) return "Paid partnership";
        if (hideAdLabel && hasAdLabel(tweet)) return "Ad label";
        return null;
    }

    /** Whether the post's author is on the "Allow ads from" list. */
    public static boolean isAdAllowed(Object jsonApiTweet) {
        if (jsonApiTweet == null) return false;
        Set<String> allowed = getAllowList();
        if (allowed.isEmpty()) return false;
        String username = getUsername(jsonApiTweet);
        return username != null && allowed.contains(username.toLowerCase());
    }

    private static boolean isPaidPartnership(Object tweet) throws Exception {
        Object disclosure = getField(tweet, contentDisclosureField());
        Object advertising = getField(disclosure, advertisingDisclosureField());
        Object paid = getField(advertising, isPaidPromotionField());
        return Boolean.TRUE.equals(paid);
    }

    /** Adds a hidden post to the "Recently hidden posts" log. */
    public static void logHidden(String reason, Object jsonApiTweet) {
        String text = null;
        try {
            text = getText(jsonApiTweet);
        } catch (Exception ignored) {
        }
        HiddenPostsLog.record(reason, jsonApiTweet == null ? null : getUsername(jsonApiTweet), text);
    }

    private static String getText(Object tweet) throws Exception {
        if (tweet == null) return null;
        // Long posts only carry their first ~280 characters in legacy.full_text.
        Object text = getField(getField(getField(getField(getField(
                tweet, noteTweetField()), noteTweetResultsField()), noteTweetResultField()),
                availableNoteTweetField()), noteTweetTextField());
        if (!(text instanceof String)) text = getField(getField(tweet, legacyField()), fullTextField());
        if (!(text instanceof String)) text = getField(tweet, fullTextField());
        return text instanceof String ? (String) text : null;
    }

    private static boolean hasAdLabel(Object tweet) throws Exception {
        String text = getText(tweet);
        if (text == null) return false;
        for (String line : text.split("\n")) {
            if (AD_LABEL.matcher(line.trim()).matches()) return true;
        }
        return false;
    }

    private static String getUsername(Object tweet) {
        try {
            Object user = getAuthor(tweet);
            return user == null ? null : new TwitterUser(user).getUsername();
        } catch (Exception ex) {
            return null;
        }
    }

    /** The post's author (X's user model), or null. */
    static Object getAuthor(Object tweet) {
        try {
            Object core = getField(tweet, coreField());
            Object user = getField(core, userResultField());
            if (user == null) user = getField(getField(core, userResultsField()), userResultsResultField());
            return user;
        } catch (Exception ex) {
            return null;
        }
    }

    /** Reads a field declared on the object's class or any superclass; null-safe. */
    private static Object getField(Object obj, String name) throws Exception {
        if (obj == null) return null;
        // Several reads per post, from X's parser threads: a lock-free cache per class, no key strings.
        java.util.concurrent.ConcurrentHashMap<String, Object> byName = FIELDS.get(obj.getClass());
        if (byName == null) {
            byName = new java.util.concurrent.ConcurrentHashMap<>();
            java.util.concurrent.ConcurrentHashMap<String, Object> had = FIELDS.putIfAbsent(obj.getClass(), byName);
            if (had != null) byName = had;
        }
        Object cached = byName.get(name);
        if (cached == null) {
            Field field = null;
            for (Class<?> c = obj.getClass(); c != null && field == null; c = c.getSuperclass()) {
                try {
                    field = c.getDeclaredField(name);
                    field.setAccessible(true);
                } catch (NoSuchFieldException ignored) {
                }
            }
            cached = field == null ? NO_FIELD : field;
            byName.put(name, cached);
        }
        return cached == NO_FIELD ? null : ((Field) cached).get(obj);
    }

    private static final Object NO_FIELD = new Object();
    private static final java.util.concurrent.ConcurrentHashMap<Class<?>, java.util.concurrent.ConcurrentHashMap<String, Object>> FIELDS =
            new java.util.concurrent.ConcurrentHashMap<>();

    // region Allow list

    private static synchronized Set<String> getAllowList() {
        String raw = Pref.getAdsAllowedAccounts();
        if (!raw.equals(allowListRaw)) {
            allowListRaw = raw;
            allowList = parseAllowList(raw);
        }
        return allowList;
    }

    private static Set<String> parseAllowList(String raw) {
        Set<String> set = new LinkedHashSet<>();
        for (String handle : raw.split(",")) {
            handle = handle.trim().replaceFirst("^@", "").toLowerCase();
            if (!handle.isEmpty()) set.add(handle);
        }
        return set;
    }

    /** Share menu action: add the post's author to the allow list, or remove them. */
    public static void toggleAllowAds(Object tweetObject) {
        try {
            toggleAllowAdsFor(new Tweet(tweetObject).getTweetUsername());
        } catch (Exception ex) {
            PikoUtils.logger(ex);
        }
    }

    /** Profile overflow menu: adds the "Allow ads from account" item. */
    public static void addProfileMenuItem(Menu menu) {
        if (menu == null) return;
        if (Pref.enableAllowAdsButton() && menu.findItem(PROFILE_MENU_ITEM_ID) == null) {
            menu.add(Menu.NONE, PROFILE_MENU_ITEM_ID, Menu.CATEGORY_SECONDARY, str("piko_allow_ads_from_account"));
        }
        // The country filter's "Always show" list.
        if (SettingsStatus.countryFilter && menu.findItem(PROFILE_ALWAYS_SHOW_ID) == null) {
            menu.add(Menu.NONE, PROFILE_ALWAYS_SHOW_ID, Menu.CATEGORY_SECONDARY, str("piko_country_always_show"));
        }
    }

    /** Profile overflow menu click; returns true when the item was ours. */
    public static boolean onProfileMenuItemSelected(Object user, MenuItem item) {
        if (item != null && item.getItemId() == PROFILE_ALWAYS_SHOW_ID) {
            try {
                String username = user == null ? null : new TwitterUser(user).getUsername();
                if (username != null && !username.isEmpty()) {
                    boolean now = app.morphe.extension.twitter.patches.country.CountryExceptions.toggleAllowed(username);
                    Utils.showToastShort(str(now ? "piko_country_always_shown" : "piko_country_always_show_removed", "@" + username));
                }
            } catch (Exception ex) {
                PikoUtils.logger(ex);
            }
            return true;
        }
        if (item == null || item.getItemId() != PROFILE_MENU_ITEM_ID) return false;
        try {
            toggleAllowAdsFor(user == null ? null : new TwitterUser(user).getUsername());
        } catch (Exception ex) {
            PikoUtils.logger(ex);
        }
        return true;
    }

    private static void toggleAllowAdsFor(String username) {
        try {
            if (username == null || username.isEmpty()) return;

            Set<String> allowed = new LinkedHashSet<>(getAllowList());
            boolean nowAllowed = allowed.add(username.toLowerCase());
            if (!nowAllowed) allowed.remove(username.toLowerCase());
            Pref.setAdsAllowedAccounts(String.join(", ", allowed));

            Utils.showToastShort(str(
                    nowAllowed ? "piko_ads_allowed_account_added" : "piko_ads_allowed_account_removed",
                    "@" + username
            ));
        } catch (Exception ex) {
            PikoUtils.logger(ex);
        }
    }

    // endregion
}
