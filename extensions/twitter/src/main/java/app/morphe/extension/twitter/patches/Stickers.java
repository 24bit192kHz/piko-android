/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.morphe.extension.twitter.patches;

import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;

/** Sticker picker helpers for the "Sticker cache and recents" patch (X 12.19.1). */
@SuppressWarnings("unused")
public final class Stickers {
    private static Field nameField;

    private Stickers() {}

    /**
     * True when the picker's category list holds X's "recently_used" category, so the picker puts it on the
     * first tab. X's own recent-first layout breaks (blank page, shifted tabs) when there is no such category.
     */
    public static boolean hasRecent(List<?> categories) {
        if (categories == null) return false;
        try {
            for (Object category : categories) {
                if (category == null) continue;
                Field f = nameField;
                if (f == null) {
                    for (Field candidate : category.getClass().getFields()) {
                        if (candidate.getType() != String.class) continue;
                        Object value = candidate.get(category);
                        if ("recently_used".equals(value)) {
                            nameField = candidate;
                            return true;
                        }
                    }
                    continue;
                }
                if ("recently_used".equals(f.get(category))) return true;
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    /** X keeps recent sticker ids oldest first (a capped LinkedHashMap); the picker shows the newest first. */
    public static LinkedHashSet<?> newestFirst(LinkedHashSet<?> ids) {
        if (ids == null || ids.size() < 2) return ids;
        ArrayList<Object> list = new ArrayList<>(ids);
        Collections.reverse(list);
        return new LinkedHashSet<>(list);
    }
}
