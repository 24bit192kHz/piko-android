/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.morphe.extension.twitter.patches.dm;

import android.app.Activity;
import android.app.AlertDialog;
import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.Toast;

import org.json.JSONObject;

import java.lang.ref.WeakReference;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import app.morphe.extension.crimera.PikoUtils;

/**
 * Archived chats for X Chat, which this X version doesn't have (X added them in 12.44).
 * <p>
 * Long-pressing a chat in the inbox opens a menu with X's own actions plus Archive, and a way to see the
 * archived chats. Archived chats leave the inbox until a newer message arrives in them. Each archive is
 * also sent to X (xchat_archive_conversation), so newer X versions and the web show the same.
 */
@SuppressWarnings("unused")
public final class ChatArchive {
    private static final String STORE = "piko_chat_archive";
    private static final String KEY = "archived";

    private static final String ARCHIVE_ID = "gej8xsEgeXQlYu4Oydkpfg";
    private static final String ARCHIVE_DOC = "mutation ArchiveConversationMutation($conversationId: String!, $action_signatures: [ActionSignatureInput!]) { xchat_archive_conversation(conversation_id: $conversationId, action_signatures: $action_signatures, safety_level: XChat) { __typename error_code } }";
    private static final String UNARCHIVE_ID = "JIPT6zWrta18X6OEgl5Xhw";
    private static final String UNARCHIVE_DOC = "mutation UnarchiveConversationMutation($conversationId: String!, $action_signatures: [ActionSignatureInput!]) { xchat_unarchive_conversation(conversation_id: $conversationId, action_signatures: $action_signatures, safety_level: XChat) { __typename error_code } }";

    private static final Handler main = new Handler(Looper.getMainLooper());

    /** Conversation id → when it was archived (ms). A chat with a newer message is back in the inbox. */
    private static JSONObject archived;
    private static volatile boolean showArchived;

    private static WeakReference<Object> driver = new WeakReference<>(null);
    private static final List<WeakReference<Object>> clients = new ArrayList<>();
    private static WeakReference<Activity> resumed = new WeakReference<>(null);
    private static int started;
    private static boolean lifecycle;

    private static Object pendingDismiss, pendingAction;
    private static AlertDialog dialog;

    // region placeholders (the patch fills them in)

    /** The class of X Chat's MuteConversationMutation: its answer parser and root field are reused. */
    private static String muteMutationClass() {
        return "";
    }

    /** The JSON writer's name(String) method. */
    private static String writerNameMethod() {
        return "";
    }

    /** Apollo's String adapter: "class.field". */
    private static String stringAdapterField() {
        return "";
    }

    // endregion

    // region storage

    private static SharedPreferences prefs() {
        return app.morphe.extension.shared.Utils.getContext().getSharedPreferences(STORE, Context.MODE_PRIVATE);
    }

    private static synchronized JSONObject archived() {
        if (archived == null) {
            try {
                archived = new JSONObject(prefs().getString(KEY, "{}"));
            } catch (Throwable t) {
                archived = new JSONObject();
            }
        }
        return archived;
    }

    private static synchronized void save() {
        prefs().edit().putString(KEY, archived().toString()).apply();
    }

    private static synchronized boolean isArchived(String id) {
        return archived().has(id);
    }

    // endregion

    // region the inbox queries

    /** Injection point: the X Chat database runs an inbox query. */
    public static void driver(Object sqlDriver) {
        if (sqlDriver != null && driver.get() != sqlDriver) driver = new WeakReference<>(sqlDriver);
    }

    /**
     * Injection point: one of the inbox's queries (all chats, direct, groups, unread) is about to run.
     * Leaves archived chats out, or keeps only them while the archive is shown.
     */
    public static String sql(String sql) {
        try {
            if (sql == null || !sql.contains("FROM dm_conv_previews")) return sql;
            int limit = sql.lastIndexOf("LIMIT ?");
            if (limit < 0 || sql.contains("conversation_id IN")) return sql;

            String match = archivedExpression();
            String condition;
            if (showArchived) condition = match == null ? "0" : match;
            else if (match == null) return sql;
            else condition = "NOT " + match;

            String head = sql.substring(0, limit);
            int from = head.indexOf("FROM dm_conv_previews");
            boolean hasWhere = head.indexOf("WHERE ", from) >= 0;
            String trimmed = head.replaceAll("\\s+$", "");
            return trimmed + (hasWhere ? " AND " : "\nWHERE ") + condition + "\n" + sql.substring(limit);
        } catch (Throwable t) {
            PikoUtils.logger(t);
            return sql;
        }
    }

    private static synchronized String archivedExpression() {
        JSONObject all = archived();
        if (all.length() == 0) return null;
        StringBuilder b = new StringBuilder("(");
        Iterator<String> keys = all.keys();
        boolean first = true;
        while (keys.hasNext()) {
            String id = keys.next();
            long at = all.optLong(id);
            if (!first) b.append(" OR ");
            first = false;
            b.append("(conversation_id = '").append(id.replace("'", "''")).append("' AND sortingTimestamp <= ").append(at).append(')');
        }
        return b.append(')').toString();
    }

    /** Runs the inbox queries again. */
    private static void refresh() {
        Object d = driver.get();
        if (d == null) return;
        new Thread(() -> {
            try {
                for (Method m : d.getClass().getMethods()) {
                    Class<?>[] p = m.getParameterTypes();
                    if (p.length == 1 && p[0] == String[].class && m.getReturnType() == void.class && m.isVarArgs()) {
                        m.invoke(d, (Object) new String[]{"dm_conversation", "dm_entry"});
                        return;
                    }
                }
                PikoUtils.logger("chat archive: no notify method on " + d.getClass().getName());
            } catch (Throwable t) {
                PikoUtils.logger(t);
            }
        }, "piko-chat-archive").start();
    }

    // endregion

    // region the inbox filter menu (All, Unread, Direct, Groups, Requests, ... + Archived chats)

    /** Marks Piko's "Archived chats" row: X's category row for Requests with this count. */
    private static final int MARKER = -1729;
    private static final ThreadLocal<Object> labelFor = new ThreadLocal<>();
    private static final Object PILL = new Object();

    /**
     * Injection point: the filter menu's state is built from its rows. Piko's row goes after Requests, and
     * while the archive is shown it is the selected one.
     */
    public static List<?> menuItems(List<?> items) {
        if (items == null || items.isEmpty()) return items;
        try {
            List<Object> out = new ArrayList<>(items.size() + 1);
            boolean added = false;
            for (Object item : items) {
                Object action = fieldOfType(item, Object.class, "action");
                Object category = action == null ? null : enumIn(action);
                if (category != null && showArchived && isSelected(item)) item = copyRow(item, action, false);
                out.add(item);
                if (!added && category != null && "Requests".equals(((Enum<?>) category).name())) {
                    Object marker = action.getClass().getConstructor(category.getClass(), int.class, boolean.class)
                            .newInstance(category, MARKER, false);
                    out.add(copyRow(item, marker, showArchived));
                    added = true;
                }
            }
            return added ? out : items;
        } catch (Throwable t) {
            PikoUtils.logger(t);
            return items;
        }
    }

    /** Injection point: a menu event. Piko's row shows the archive (and closes the menu); X's rows leave it. */
    public static Object dropdownEvent(Object event) {
        try {
            Object action = null;
            for (Field f : event.getClass().getDeclaredFields()) {
                if (java.lang.reflect.Modifier.isStatic(f.getModifiers())) continue;
                f.setAccessible(true);
                action = f.get(event);
            }
            if (action == null || enumIn(action) == null) return event;
            if (isMarker(action)) {
                main.post(() -> {
                    Activity a = resumed.get();
                    if (archived().length() == 0) {
                        if (a != null) toast(a, text("No archived chats", "لا توجد محادثات مؤرشفة"));
                        return;
                    }
                    showArchived = true;
                    refresh();
                });
                Object dismiss = dismissEvent(event);
                return dismiss != null ? dismiss : event;
            }
            if (showArchived) {
                showArchived = false;
                refresh();
            }
        } catch (Throwable t) {
            PikoUtils.logger(t);
        }
        return event;
    }

    /** Injection point: a menu row's text is drawn from its action (its label is asked for next). */
    public static void menuAction(Object action) {
        try {
            labelFor.set(action != null && isMarker(action) ? action : null);
        } catch (Throwable t) {
            labelFor.set(null);
        }
    }

    /** Injection point: the menu's button asks for the selected category's label. */
    public static void pill() {
        labelFor.set(PILL);
    }

    /** Injection point: a category's label; null leaves X's. */
    public static String label() {
        Object what = labelFor.get();
        labelFor.set(null);
        if (what == null) return null;
        if (what == PILL) return showArchived ? text("Archived", "المؤرشفة") : null;
        return text("Archived chats", "المحادثات المؤرشفة") + count();
    }

    private static boolean isMarker(Object action) throws Exception {
        for (Field f : action.getClass().getDeclaredFields()) {
            if (f.getType() == int.class && !java.lang.reflect.Modifier.isStatic(f.getModifiers())) {
                f.setAccessible(true);
                return f.getInt(action) == MARKER;
            }
        }
        return false;
    }

    /** The category enum a category row's action holds, or null for Settings / Mark all as read. */
    private static Object enumIn(Object action) throws Exception {
        for (Field f : action.getClass().getDeclaredFields()) {
            if (f.getType().isEnum() && !java.lang.reflect.Modifier.isStatic(f.getModifiers())) {
                f.setAccessible(true);
                return f.get(action);
            }
        }
        return null;
    }

    private static boolean isSelected(Object row) throws Exception {
        for (Field f : row.getClass().getDeclaredFields()) {
            if (f.getType() == boolean.class && !java.lang.reflect.Modifier.isStatic(f.getModifiers())) {
                f.setAccessible(true);
                return f.getBoolean(row);
            }
        }
        return false;
    }

    /** A clickable row like {@code row} with another action and selection (same background). */
    private static Object copyRow(Object row, Object action, boolean selected) throws Exception {
        float alpha = 0f;
        for (Field f : row.getClass().getDeclaredFields()) {
            if (f.getType() == float.class && !java.lang.reflect.Modifier.isStatic(f.getModifiers())) {
                f.setAccessible(true);
                alpha = f.getFloat(row);
            }
        }
        for (java.lang.reflect.Constructor<?> c : row.getClass().getConstructors()) {
            Class<?>[] p = c.getParameterTypes();
            if (p.length == 3 && p[1] == boolean.class && p[2] == float.class) return c.newInstance(action, selected, alpha);
        }
        throw new NoSuchMethodException("menu row constructor");
    }

    private static Object fieldOfType(Object o, Class<?> type, String hint) throws Exception {
        for (Field f : o.getClass().getDeclaredFields()) {
            if (java.lang.reflect.Modifier.isStatic(f.getModifiers()) || f.getType().isPrimitive()) continue;
            f.setAccessible(true);
            return f.get(o);
        }
        return null;
    }

    /** X's "close the menu" event (an object of the event's sealed parent printing DismissRequested). */
    private static Object dismissEvent(Object event) {
        Class<?> parent = event.getClass().getSuperclass();
        if (parent == null) return null;
        for (Class<?> c : parent.getDeclaredClasses()) {
            for (Field f : c.getDeclaredFields()) {
                if (!java.lang.reflect.Modifier.isStatic(f.getModifiers()) || f.getType() != c) continue;
                try {
                    f.setAccessible(true);
                    Object v = f.get(null);
                    if (v != null && "DismissRequested".equals(v.toString())) return v;
                } catch (Throwable ignored) {
                }
            }
        }
        return null;
    }

    // endregion

    // region the long-press menu

    /** Injection point: the inbox row's "menu closed" callback, just before {@link #onRow}. */
    public static void dismissCallback(Object onDismiss) {
        pendingDismiss = onDismiss;
    }

    /** Injection point: the inbox row's "menu item chosen" callback, just before {@link #onRow}. */
    public static void actionCallback(Object onAction) {
        pendingAction = onAction;
    }

    /**
     * Injection point: an inbox row is drawn. {@code actions} is non-null while its long-press menu is open:
     * Piko shows its own menu (X's actions, Archive, the archive list) instead.
     */
    public static List<?> onRow(Object preview, List<?> actions) {
        if (actions == null) return null;
        try {
            if (dialog != null) return null;
            Activity activity = resumed.get();
            String id = conversationId(preview);
            if (activity == null || id == null) return actions;
            final Object onDismiss = pendingDismiss, onAction = pendingAction;
            final List<?> menuActions = new ArrayList<>(actions);
            main.post(() -> show(activity, id, menuActions, onDismiss, onAction));
            return null;
        } catch (Throwable t) {
            PikoUtils.logger(t);
            return actions;
        }
    }

    private static void show(Activity activity, String id, List<?> actions, Object onDismiss, Object onAction) {
        if (dialog != null || activity.isFinishing()) return;
        List<String> labels = new ArrayList<>();
        for (Object a : actions) labels.add(actionLabel(activity, a));
        boolean archivedChat = isArchived(id) && showArchived;
        int archiveIndex = labels.size();
        labels.add(archivedChat ? text("Unarchive", "إلغاء الأرشفة") : text("Archive", "أرشفة"));
        int listIndex = labels.size();
        labels.add(showArchived ? text("Back to inbox", "العودة إلى المحادثات") : text("Archived chats", "المحادثات المؤرشفة") + count());

        final boolean[] handled = {false};
        dialog = new AlertDialog.Builder(activity)
                .setItems(labels.toArray(new String[0]), (d, which) -> {
                    handled[0] = true;
                    if (which < archiveIndex) {
                        invoke(onAction, actions.get(which));
                        invoke(onDismiss, null);
                    } else {
                        invoke(onDismiss, null);
                        if (which == archiveIndex) setArchived(activity, id, !archivedChat);
                        else if (which == listIndex) toggleList(activity);
                    }
                })
                .create();
        dialog.setOnDismissListener(d -> {
            dialog = null;
            if (!handled[0]) invoke(onDismiss, null);
        });
        dialog.show();
    }

    private static String count() {
        int n = archived().length();
        return n == 0 ? "" : " (" + n + ")";
    }

    private static void toggleList(Activity activity) {
        showArchived = !showArchived;
        if (showArchived) {
            toast(activity, archived().length() == 0
                    ? text("No archived chats", "لا توجد محادثات مؤرشفة")
                    : text("Archived chats. Long-press a chat to unarchive it or go back to the inbox.",
                            "المحادثات المؤرشفة. اضغط مطولًا على محادثة لإلغاء أرشفتها أو للعودة."));
            if (archived().length() == 0) showArchived = false;
        }
        refresh();
    }

    private static void setArchived(Activity activity, String id, boolean archive) {
        synchronized (ChatArchive.class) {
            try {
                if (archive) archived().put(id, System.currentTimeMillis());
                else archived().remove(id);
            } catch (Throwable t) {
                PikoUtils.logger(t);
            }
            save();
            if (showArchived && archived().length() == 0) showArchived = false;
        }
        refresh();
        toast(activity, archive ? text("Chat archived", "تمت أرشفة المحادثة") : text("Chat unarchived", "تم إلغاء أرشفة المحادثة"));
        new Thread(() -> {
            String error = sendToX(id, archive);
            if (error != null) {
                PikoUtils.logger("chat archive: X said " + error);
                main.post(() -> toast(activity, text("Saved on this phone only: X didn't accept it.",
                        "حُفظت على هذا الجوال فقط: لم يقبلها X.")));
            }
        }, "piko-chat-archive").start();
    }

    private static String actionLabel(Context c, Object action) {
        String name = String.valueOf(action);
        String res;
        switch (name) {
            case "MarkRead": res = "xchat_conversation_mark_read"; break;
            case "MarkUnread": res = "xchat_conversation_mark_unread"; break;
            case "Mute": res = "mute_conversation"; break;
            case "Unmute": res = "unmute_conversation"; break;
            case "Pin": res = "dm_pin_this_conversation"; break;
            case "Unpin": res = "dm_unpin_this_conversation"; break;
            case "Leave": res = "leave_conversation"; break;
            case "Delete": res = "xchat_delete_conversation"; break;
            default: res = null;
        }
        if (res != null) {
            int id = c.getResources().getIdentifier(res, "string", c.getPackageName());
            if (id != 0) return c.getString(id);
        }
        return name;
    }

    private static String conversationId(Object preview) throws Exception {
        if (preview == null) return null;
        for (Field f : preview.getClass().getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers())) continue;
            if (!f.getType().getName().endsWith("XConversationId")) continue;
            f.setAccessible(true);
            Object v = f.get(preview);
            if (v != null) return (String) v.getClass().getMethod("getId").invoke(v);
        }
        return null;
    }

    private static void invoke(Object function, Object arg) {
        if (function == null) return;
        try {
            for (Method m : function.getClass().getMethods()) {
                if (!m.getName().equals("invoke")) continue;
                int n = m.getParameterTypes().length;
                if (arg == null && n == 0) {
                    m.invoke(function);
                    return;
                }
                if (arg != null && n == 1) {
                    m.invoke(function, arg);
                    return;
                }
            }
        } catch (Throwable t) {
            PikoUtils.logger(t);
        }
    }

    private static String text(String en, String ar) {
        return "ar".equals(Locale.getDefault().getLanguage()) ? ar : en;
    }

    private static void toast(Context c, String s) {
        Toast.makeText(c, s, Toast.LENGTH_SHORT).show();
    }

    // endregion

    // region X

    /** Injection point: the com.x GraphQL client was created. */
    public static void onGraphqlClient(Object client) {
        synchronized (clients) {
            clients.removeIf(r -> r.get() == null || r.get() == client);
            clients.add(0, new WeakReference<>(client));
            while (clients.size() > 8) clients.remove(clients.size() - 1);
        }
        if (!lifecycle) {
            lifecycle = true;
            try {
                Context c = app.morphe.extension.shared.Utils.getContext();
                Application app = c instanceof Application ? (Application) c : (Application) c.getApplicationContext();
                app.registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
                    public void onActivityResumed(Activity a) {
                        resumed = new WeakReference<>(a);
                    }

                    public void onActivityCreated(Activity a, Bundle b) {
                    }

                    public void onActivityStarted(Activity a) {
                        started++;
                    }

                    public void onActivityPaused(Activity a) {
                    }

                    public void onActivityStopped(Activity a) {
                        // Leaving the app closes the archive list.
                        if (--started <= 0 && !a.isChangingConfigurations() && showArchived) {
                            started = 0;
                            showArchived = false;
                            refresh();
                        }
                    }

                    public void onActivitySaveInstanceState(Activity a, Bundle b) {
                    }

                    public void onActivityDestroyed(Activity a) {
                    }
                });
            } catch (Throwable t) {
                lifecycle = false;
                PikoUtils.logger(t);
            }
        }
    }

    /** Sends (un)archive to X through the app's own client: null when X accepted it, else what went wrong. */
    private static String sendToX(String id, boolean archive) {
        List<Object> list = new ArrayList<>();
        synchronized (clients) {
            for (WeakReference<Object> r : clients) {
                Object c = r.get();
                if (c != null) list.add(c);
            }
        }
        if (list.isEmpty()) return "no X client";
        String last = null;
        for (Object client : list) {
            try {
                Object result = execute(client, id, archive);
                String s = String.valueOf(result);
                PikoUtils.logger("chat archive: " + (archive ? "archive " : "unarchive ") + id + " -> " + (s.length() > 300 ? s.substring(0, 300) : s));
                if (s.startsWith("Success(")) return null;
                last = s;
            } catch (Throwable t) {
                PikoUtils.logger(t);
                last = String.valueOf(t);
            }
        }
        return last;
    }

    private static Object execute(Object client, String id, boolean archive) throws Exception {
        ClassLoader cl = client.getClass().getClassLoader();
        Class<?> continuationClass = Class.forName("kotlin.coroutines.Continuation", true, cl);
        Method execute = null;
        for (Class<?> iface : allInterfaces(client.getClass())) {
            for (Method m : iface.getDeclaredMethods()) {
                Class<?>[] p = m.getParameterTypes();
                if (Modifier.isStatic(m.getModifiers()) && p.length == 6 && p[0] == iface && p[1].isInterface()
                        && p[2].getName().equals("kotlin.collections.builders.MapBuilder")
                        && p[4] == continuationClass && p[5] == int.class) {
                    execute = m;
                    break;
                }
            }
            if (execute != null) break;
        }
        if (execute == null) throw new IllegalStateException("GraphQL mutation call not found");
        execute.setAccessible(true);

        Class<?> mutationInterface = execute.getParameterTypes()[1];
        Class<?> mute = Class.forName(muteMutationClass(), true, cl);
        Method adapterMethod = findNoArg(mutationInterface, "adapter");
        Method rootMethod = findNoArg(mutationInterface, "d");
        Object adapter = staticOfType(mute, adapterMethod.getReturnType());
        Object root = staticOfType(mute, rootMethod.getReturnType());

        String adapterRef = stringAdapterField();
        int dot = adapterRef.lastIndexOf('.');
        Field adapterField = Class.forName(adapterRef.substring(0, dot), true, cl).getDeclaredField(adapterRef.substring(dot + 1));
        adapterField.setAccessible(true);
        Object stringAdapter = adapterField.get(null);

        final String opId = archive ? ARCHIVE_ID : UNARCHIVE_ID;
        final String doc = archive ? ARCHIVE_DOC : UNARCHIVE_DOC;
        final String opName = archive ? "ArchiveConversationMutation" : "UnarchiveConversationMutation";
        Object mutation = Proxy.newProxyInstance(cl, new Class<?>[]{mutationInterface}, (proxy, method, args) -> {
            String n = method.getName();
            int argc = args == null ? 0 : args.length;
            switch (n) {
                case "a":
                    if (argc == 0) return opId;
                    break;
                case "c":
                    if (argc == 0) return doc;
                    break;
                case "name":
                    return opName;
                case "adapter":
                    return adapter;
                case "d":
                    if (argc == 0) return root;
                    break;
                case "b":
                    if (argc == 3) {
                        Object writer = args[0];
                        Method name = null;
                        for (Method m : writer.getClass().getMethods()) {
                            if (m.getName().equals(writerNameMethod()) && m.getParameterTypes().length == 1
                                    && m.getParameterTypes()[0] == String.class) name = m;
                        }
                        if (name == null) throw new IllegalStateException("JSON writer name() not found");
                        name.invoke(writer, "conversationId");
                        for (Method m : stringAdapter.getClass().getMethods()) {
                            Class<?>[] p = m.getParameterTypes();
                            if (m.getName().equals("a") && p.length == 3 && p[2] == Object.class && p[0].isInstance(writer)) {
                                m.invoke(stringAdapter, writer, args[1], id);
                                return null;
                            }
                        }
                        throw new IllegalStateException("String adapter not found");
                    }
                    break;
                case "hashCode":
                    return System.identityHashCode(proxy);
                case "equals":
                    return proxy == args[0];
                case "toString":
                    return opName + "(conversationId=" + id + ")";
            }
            return null;
        });

        Class<?> emptyContextClass = Class.forName("kotlin.coroutines.EmptyCoroutineContext", true, cl);
        Object emptyContext = staticOfType(emptyContextClass, emptyContextClass);
        Object suspended = Class.forName("kotlin.coroutines.intrinsics.CoroutineSingletons", true, cl)
                .getField("COROUTINE_SUSPENDED").get(null);
        final Object[] box = new Object[1];
        final CountDownLatch done = new CountDownLatch(1);
        Object continuation = Proxy.newProxyInstance(cl, new Class<?>[]{continuationClass}, (proxy, method, args) -> {
            switch (method.getName()) {
                case "getContext":
                    return emptyContext;
                case "resumeWith":
                    box[0] = args[0];
                    done.countDown();
                    return null;
                case "hashCode":
                    return System.identityHashCode(proxy);
                case "equals":
                    return proxy == args[0];
                case "toString":
                    return "PikoContinuation";
                default:
                    return null;
            }
        });
        Object direct = execute.invoke(null, client, mutation, null, null, continuation, 6);
        Object value = direct;
        if (direct == suspended) {
            if (!done.await(30, TimeUnit.SECONDS)) throw new IllegalStateException("X timed out");
            value = box[0];
        }
        if (value != null && value.getClass().getName().equals("kotlin.Result$Failure")) {
            Field f = value.getClass().getDeclaredField("exception");
            f.setAccessible(true);
            Object t = f.get(value);
            throw t instanceof Exception ? (Exception) t : new IllegalStateException(String.valueOf(t));
        }
        return value;
    }

    private static List<Class<?>> allInterfaces(Class<?> c) {
        List<Class<?>> out = new ArrayList<>();
        for (Class<?> k = c; k != null; k = k.getSuperclass()) {
            for (Class<?> i : k.getInterfaces()) if (!out.contains(i)) out.add(i);
        }
        return out;
    }

    private static Method findNoArg(Class<?> iface, String name) throws NoSuchMethodException {
        for (Method m : iface.getMethods()) {
            if (m.getName().equals(name) && m.getParameterTypes().length == 0) return m;
        }
        throw new NoSuchMethodException(iface.getName() + "." + name);
    }

    private static Object staticOfType(Class<?> owner, Class<?> type) throws Exception {
        for (Field f : owner.getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers()) && type.isAssignableFrom(f.getType())) {
                f.setAccessible(true);
                Object v = f.get(null);
                if (v != null) return v;
            }
        }
        throw new NoSuchFieldException(type.getName() + " in " + owner.getName());
    }

    // endregion
}
