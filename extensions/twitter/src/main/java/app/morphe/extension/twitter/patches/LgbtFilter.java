/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.morphe.extension.twitter.patches;

import android.content.Context;
import android.content.SharedPreferences;

import java.util.Iterator;
import java.util.LinkedHashSet;

import app.morphe.extension.twitter.Utils;
import app.morphe.extension.twitter.entity.Tweet;
import app.morphe.extension.twitter.entity.TwitterUser;
import app.morphe.extension.twitter.settings.Settings;

/**
 * Hides LGBT content: posts whose text, author's display name, bio or location holds a word of the
 * list (emoji included). Only data X already sends is read: the name, bio and location come with the author
 * of every post in a timeline answer, so nothing is looked up. Authors caught that way are kept
 * in a list, so their posts also go when a row is drawn from X's own cache (no bio there); a
 * later answer that shows them clean takes them off it again.
 */
public final class LgbtFilter {
    private LgbtFilter() {
    }

    private static final int MAX_AUTHORS = 5000;

    public static boolean on() {
        try {
            if (!Boolean.TRUE.equals(Utils.getBooleanPref(Settings.HIDE_LGBT))) return false;
        } catch (Throwable t) {
            if (!Settings.HIDE_LGBT.defaultValue) return false;
        }
        return words().length > 0;
    }

    // region words

    private static String wordsRaw;
    private static String[] words = new String[0];
    private static boolean[][] edges = new boolean[0][];

    private static synchronized String[] words() {
        String raw;
        try {
            raw = Utils.getStringPref(Settings.HIDE_LGBT_WORDS);
        } catch (Throwable t) {
            raw = Settings.HIDE_LGBT_WORDS.defaultValue;
        }
        if (raw == null) raw = "";
        if (!raw.equals(wordsRaw)) {
            LinkedHashSet<String> set = new LinkedHashSet<>();
            for (String w : raw.split("[,،\n]")) {
                String n = MutedWords.norm(w);
                if (!n.isEmpty()) set.add(n);
            }
            words = set.toArray(new String[0]);
            edges = new boolean[words.length][];
            for (int i = 0; i < words.length; i++) {
                String w = words[i];
                edges[i] = new boolean[]{boundary(w.codePointAt(0)), boundary(w.codePointBefore(w.length()))};
            }
            wordsRaw = raw;
        }
        return words;
    }

    // Same edges as Piko's muted words: Latin-like words match whole words only, Arabic ones also
    // inside a word (prefixes), emoji anywhere.
    private static boolean boundary(int cp) {
        return Character.isLetterOrDigit(cp) && Character.UnicodeScript.of(cp) != Character.UnicodeScript.ARABIC;
    }

    /** The word of the list the text holds, or null. */
    static String match(String text) {
        if (text == null || text.isEmpty()) return null;
        String[] ws = words();
        boolean[][] e;
        synchronized (LgbtFilter.class) {
            e = edges;
            if (e.length != ws.length) return null;
        }
        String t = MutedWords.norm(text);
        for (int i = 0; i < ws.length; i++) {
            String w = ws[i];
            for (int at = t.indexOf(w); at >= 0; at = t.indexOf(w, at + 1)) {
                int end = at + w.length();
                if (e[i][0] && at > 0 && Character.isLetterOrDigit(t.codePointBefore(at))) continue;
                if (e[i][1] && end < t.length() && Character.isLetterOrDigit(t.codePointAt(end))) continue;
                return w;
            }
        }
        return null;
    }

    // endregion

    // region authors caught before

    private static LinkedHashSet<Long> authors;

    private static SharedPreferences store() {
        return app.morphe.extension.shared.Utils.getContext().getSharedPreferences("piko_lgbt_filter", Context.MODE_PRIVATE);
    }

    private static synchronized LinkedHashSet<Long> authors() {
        if (authors == null) {
            authors = new LinkedHashSet<>();
            try {
                for (String s : store().getString("authors", "").split(",")) {
                    if (!s.isEmpty()) authors.add(Long.parseLong(s));
                }
            } catch (Throwable ignored) {
            }
        }
        return authors;
    }

    private static synchronized void setAuthor(long id, boolean caught) {
        LinkedHashSet<Long> set = authors();
        boolean changed;
        if (caught) {
            changed = set.remove(id) | true; // newest last
            set.add(id);
            if (set.size() > MAX_AUTHORS) {
                Iterator<Long> it = set.iterator();
                it.next();
                it.remove();
            }
        } else {
            changed = set.remove(id);
        }
        if (!changed) return;
        StringBuilder sb = new StringBuilder();
        for (Long a : set) {
            if (sb.length() > 0) sb.append(',');
            sb.append(a);
        }
        try {
            store().edit().putString("authors", sb.toString()).apply();
        } catch (Throwable ignored) {
        }
    }

    private static synchronized boolean caughtBefore(Long id) {
        return id != null && authors().contains(id);
    }

    // endregion

    /**
     * Parse time (SponsoredPosts): why a post with this text by this author (X's user model)
     * goes, or null. The author's name and bio are checked here and the verdict is remembered.
     */
    static String reasonFor(String text, Object author) {
        String why = null;
        if (author != null) {
            try {
                TwitterUser user = new TwitterUser(author);
                long id = user.getId();
                String name = user.getName();
                String bio = user.getDescription();
                String where = user.getLocation();
                String w = match(name);
                if (w != null) why = "LGBT: " + w + " in name";
                else if ((w = match(bio)) != null) why = "LGBT: " + w + " in bio";
                else if ((w = match(where)) != null) why = "LGBT: " + w + " in location";
                // Only a full user (name and bio sent) can clear an author caught before.
                if (id > 0 && (why != null || (name != null && bio != null))) setAuthor(id, why != null);
                if (why == null && bio == null && caughtBefore(id)) why = "LGBT: author hidden before";
            } catch (Throwable ignored) {
            }
        }
        if (why == null) {
            String w = match(text);
            if (w != null) why = "LGBT: " + w;
        }
        return why;
    }

    /** Draw time (MutedWords.onBar): whether the row's post goes (rows from X's cache included). */
    static boolean hidesRow(Object tweet) {
        if (tweet == null || !on()) return false;
        try {
            Tweet t = new Tweet(tweet);
            if (MutedWords.isOpenPost(t.getTweetId())) return false;
            if (caughtBefore(t.getTweetUserId())) return true;
            if (match(t.getTweetProfileName()) != null) return true;
            String text = t.getLongText();
            if (text == null) text = t.getShortText();
            return match(text) != null;
        } catch (Throwable t) {
            return false;
        }
    }
}
