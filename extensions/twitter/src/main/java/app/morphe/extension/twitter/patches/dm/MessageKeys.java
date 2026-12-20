/*
 * Copyright (C) 2026 piko <https://github.com/crimera/piko>
 *
 * See the included NOTICE file for GPLv3 §7(b) terms that apply to this code.
 */

package app.morphe.extension.twitter.patches.dm;

import android.content.Context;
import android.content.SharedPreferences;

import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

/**
 * X Chat messages sent by newer clients (the web since December 2026).
 * <p>
 * They set contents_encryption_version 1: the contents are encrypted with a key made for that message,
 * HKDF-SHA256(conversation key, "xchat-message-key", "sender:message id"), and each attached file with
 * HKDF-SHA256(message key, "xchat-attachment-key", attachment id). This X version only tries the conversation
 * key, can't open them and never shows them. It also drops the version field when it stores an event, so the
 * message key is tried whenever the conversation key fails (the encryption is authenticated: a wrong key fails).
 */
@SuppressWarnings("unused")
public final class MessageKeys {
    private static final String STORE = "piko_chat_media_keys";
    private static final int NONCE = 24;
    private static final int MAX_MESSAGES = 8000;
    private static final int MAX_MEDIA = 2000;

    /** Nonce of the encrypted contents → {sender id, message id}. */
    private static final Map<String, String[]> messages = Collections.synchronizedMap(
            new LinkedHashMap<String, String[]>() {
                @Override
                protected boolean removeEldestEntry(Map.Entry<String, String[]> eldest) {
                    return size() > MAX_MESSAGES;
                }
            });

    private static volatile Method detailValue;
    private static volatile Field contentsField, bytesField;
    private static volatile Method openEasy;
    private static volatile Object secretBox;

    // region messages

    /** Injection point: a message event was read from X or from the app's database. */
    public static void onEvent(String messageId, String senderId, Object detail) {
        try {
            if (messageId == null || senderId == null || detail == null
                    || !detail.getClass().getName().endsWith("$MessageCreateEvent")) return;
            if (detailValue == null) detailValue = detail.getClass().getMethod("getValue");
            Object message = detailValue.invoke(detail);
            if (message == null) return;
            if (contentsField == null) contentsField = message.getClass().getField("contents");
            Object contents = contentsField.get(message);
            if (contents == null) return;
            if (bytesField == null) bytesField = fieldOfType(contents.getClass(), byte[].class);
            byte[] bytes = (byte[]) bytesField.get(contents);
            if (bytes != null && bytes.length > NONCE) messages.put(nonce(bytes), new String[]{senderId, messageId});
        } catch (Throwable ignored) {
        }
    }

    /**
     * Injection point: X tried to decrypt something with a conversation key.
     *
     * @param result what it got: null when the key doesn't open it
     */
    public static Object open(Object result, byte[] conversationKey, byte[] data) {
        if (result != null || conversationKey == null || data == null || data.length <= NONCE) return result;
        try {
            String[] ids = messages.get(nonce(data));
            if (ids == null) return null;
            byte[] opened = secretBoxOpen(data, messageKey(conversationKey, ids[0], ids[1]));
            if (opened != null) rememberMedia(opened, ids[0], ids[1]);
            return opened;
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static String nonce(byte[] data) {
        return new String(data, 0, NONCE, StandardCharsets.ISO_8859_1);
    }

    /** X's own libsodium wrapper. Its method name is mangled (openEasy-…), so it is found by shape. */
    private static byte[] secretBoxOpen(byte[] data, byte[] key) throws Exception {
        if (openEasy == null) {
            Class<?> c = Class.forName("com.ionspin.kotlin.crypto.secretbox.SecretBox");
            secretBox = c.getField("INSTANCE").get(null);
            for (Method m : c.getMethods()) {
                if (m.getName().startsWith("openEasy") && m.getParameterTypes().length == 3) {
                    openEasy = m;
                    break;
                }
            }
        }
        try {
            return (byte[]) openEasy.invoke(secretBox, Arrays.copyOfRange(data, NONCE, data.length),
                    Arrays.copyOf(data, NONCE), key);
        } catch (java.lang.reflect.InvocationTargetException wrongKey) {
            return null;
        }
    }

    // endregion

    // region files

    /**
     * Injection point: X is about to download and decrypt a file of a chat.
     *
     * @param url its address, …/xchat_media/<conversation>/<hash key>
     * @param key X's holder of the conversation key (one SecretKeySpec field)
     * @return the same holder, or one with the file's own key
     */
    public static Object mediaKey(String url, Object key) {
        if (url == null || key == null) return key;
        try {
            String saved = prefs().getString(url.substring(url.lastIndexOf('/') + 1), null);
            if (saved == null) return key;
            String[] ids = saved.split("\\|", 4); // time, sender id, message id, attachment id
            byte[] conversationKey = ((SecretKeySpec) fieldOfType(key.getClass(), SecretKeySpec.class).get(key)).getEncoded();
            byte[] fileKey = hkdf(messageKey(conversationKey, ids[1], ids[2]), "xchat-attachment-key", ids[3]);
            Constructor<?> holder = key.getClass().getDeclaredConstructor(SecretKeySpec.class);
            holder.setAccessible(true);
            return holder.newInstance(new SecretKeySpec(fileKey, "AES"));
        } catch (Throwable ignored) {
            return key;
        }
    }

    /** Only ids are stored (never keys): which message and attachment each file belongs to. */
    private static void rememberMedia(byte[] entry, String senderId, String messageId) {
        try {
            Map<String, String> files = files(entry, messageId);
            if (files.isEmpty()) return;
            SharedPreferences prefs = prefs();
            SharedPreferences.Editor edit = prefs.edit();
            Map<String, ?> all = prefs.getAll();
            if (all.size() > MAX_MEDIA) {
                List<String> oldest = new ArrayList<>(all.keySet());
                Collections.sort(oldest, (a, b) -> String.valueOf(all.get(a)).compareTo(String.valueOf(all.get(b))));
                for (String file : oldest.subList(0, MAX_MEDIA / 4)) edit.remove(file);
            }
            for (Map.Entry<String, String> file : files.entrySet()) {
                edit.putString(file.getKey(), System.currentTimeMillis() + "|" + senderId + "|" + messageId + "|" + file.getValue());
            }
            edit.apply();
        } catch (Throwable ignored) {
        }
    }

    private static SharedPreferences prefs() {
        return app.morphe.extension.shared.Utils.getContext().getSharedPreferences(STORE, Context.MODE_PRIVATE);
    }

    /** File hash key → attachment id, from a MessageEntryHolder (Thrift binary): holder.1 contents.1 message.3 attachments. */
    static Map<String, String> files(byte[] entry, String messageId) {
        Map<String, String> files = new LinkedHashMap<>();
        Object attachments = get(get(get(readStruct(ByteBuffer.wrap(entry), 0), 1), 1), 3);
        if (!(attachments instanceof List)) return files;
        int index = 0;
        for (Object attachment : (List<?>) attachments) {
            String fallback = index == 0 ? messageId : messageId + "#" + index;
            index++;
            Object media = get(attachment, 1), url = get(attachment, 3);
            add(files, get(media, 1), get(media, 7), fallback);
            add(files, get(get(url, 2), 1), get(url, 5), fallback); // banner
            add(files, get(get(url, 3), 1), get(url, 5), fallback); // favicon
        }
        return files;
    }

    private static void add(Map<String, String> files, Object hashKey, Object attachmentId, String fallback) {
        if (hashKey instanceof byte[]) {
            files.put(utf8(hashKey), attachmentId instanceof byte[] ? utf8(attachmentId) : fallback);
        }
    }

    private static String utf8(Object bytes) {
        return new String((byte[]) bytes, StandardCharsets.UTF_8);
    }

    private static Object get(Object struct, int field) {
        return struct instanceof Map ? ((Map<?, ?>) struct).get(field) : null;
    }

    private static Map<Integer, Object> readStruct(ByteBuffer in, int depth) {
        if (depth > 32) throw new IllegalStateException("too deep");
        Map<Integer, Object> fields = new LinkedHashMap<>();
        while (in.hasRemaining()) {
            int type = in.get();
            if (type == 0) break;
            int id = in.getShort();
            fields.put(id, readValue(in, type, depth));
        }
        return fields;
    }

    private static Object readValue(ByteBuffer in, int type, int depth) {
        switch (type) {
            case 2:
            case 3:
                return in.get();
            case 6:
                return in.getShort();
            case 8:
                return in.getInt();
            case 4:
            case 10:
                return in.getLong();
            case 11: {
                int length = in.getInt();
                if (length < 0 || length > in.remaining()) throw new IllegalStateException("bad length");
                byte[] bytes = new byte[length];
                in.get(bytes);
                return bytes;
            }
            case 12:
                return readStruct(in, depth + 1);
            case 13: {
                int key = in.get(), value = in.get();
                for (int n = in.getInt(); n > 0; n--) {
                    readValue(in, key, depth + 1);
                    readValue(in, value, depth + 1);
                }
                return null;
            }
            case 14:
            case 15: {
                int element = in.get();
                List<Object> list = new ArrayList<>();
                for (int n = in.getInt(); n > 0; n--) list.add(readValue(in, element, depth + 1));
                return list;
            }
            default:
                throw new IllegalStateException("type " + type);
        }
    }

    // endregion

    static byte[] messageKey(byte[] conversationKey, String senderId, String messageId) throws Exception {
        return hkdf(conversationKey, "xchat-message-key", senderId + ":" + messageId);
    }

    /** HKDF-SHA256 with a 32 byte result, so a single expand block. */
    static byte[] hkdf(byte[] key, String salt, String info) throws Exception {
        byte[] prk = hmac(salt.getBytes(StandardCharsets.UTF_8), key);
        byte[] label = info.getBytes(StandardCharsets.UTF_8);
        byte[] block = Arrays.copyOf(label, label.length + 1);
        block[label.length] = 1;
        return hmac(prk, block);
    }

    private static byte[] hmac(byte[] key, byte[] data) throws Exception {
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(key, "HmacSHA256"));
        return mac.doFinal(data);
    }

    private static Field fieldOfType(Class<?> c, Class<?> type) throws NoSuchFieldException {
        for (Class<?> k = c; k != null; k = k.getSuperclass()) {
            for (Field f : k.getDeclaredFields()) {
                if (f.getType() == type && !Modifier.isStatic(f.getModifiers())) {
                    f.setAccessible(true);
                    return f;
                }
            }
        }
        throw new NoSuchFieldException(type.getName());
    }
}
