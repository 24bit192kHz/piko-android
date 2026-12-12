package app.morphe.extension.twitter.patches;

import android.app.Application;
import android.os.Build;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

import app.morphe.extension.crimera.PikoUtils;
import app.morphe.extension.twitter.Utils;
import app.morphe.extension.twitter.settings.Settings;

/**
 * Crash reports. An uncaught exception writes a small text file; on the next launch, if "Send crash reports"
 * is on, the report is stripped of anything personal and posted to the Piko crash Worker.
 * Sent: app/Piko/Android versions, device model, exception class, message, stack frames. Never: account,
 * posts, URLs, file paths, IDs, addresses. The Worker re-applies the same redaction before storing anything.
 * The rules match crashreport/worker/src/scrub.js and ios/Piko/PikoCrash.m.
 */
public final class CrashReports {
    static final String URL_ = "https://piko-crash.24bit.cfd/v1/crash";
    private static final long WEEK_MS = 7L * 24 * 3600 * 1000;
    private static boolean installed;

    private CrashReports() {
    }

    private static final Object[][] RULES = {
            {"\\b[a-z][a-z0-9+.-]{1,15}://[^\\s'\"<>)\\]]+", "<url>"},
            {"[^\\s@<>()'\"]+@[^\\s@<>()'\"]+\\.[a-z]{2,}", "<email>"},
            {"(^|[^\\w])@\\w{1,30}", "$1@<user>"},
            {"\\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\\b", "<uuid>"},
            {"(?:/private)?/var/mobile/[^\\s'\")]*", "<path>"},
            {"/Users/[^\\s'\")]*", "<path>"},
            {"/(?:data/user/\\d+|data/data|storage/emulated/\\d+|sdcard)/[^\\s'\")]*", "<path>"},
            {"\\b0x[0-9a-f]{5,}\\b", "0x?"},
            {"\\b(?:\\d{1,3}\\.){3}\\d{1,3}\\b", "<ip>"},
            {"\\d{5,}", "<n>"},
    };
    private static final Pattern[] PATTERNS = new Pattern[RULES.length];
    private static final Pattern TOKEN = Pattern.compile("[A-Za-z0-9_\\-+/=]{24,}");

    static {
        for (int i = 0; i < RULES.length; i++)
            PATTERNS[i] = Pattern.compile((String) RULES[i][0], Pattern.CASE_INSENSITIVE);
    }

    static String scrub(String s, boolean tokens) {
        String out = s == null ? "" : s;
        for (int i = 0; i < RULES.length; i++) out = PATTERNS[i].matcher(out).replaceAll((String) RULES[i][1]);
        if (tokens) out = TOKEN.matcher(out).replaceAll("<token>");
        return out;
    }

    private static String cut(String s, int n) {
        return s.length() > n ? s.substring(0, n) : s;
    }

    private static String safe(String s) {
        String t = cut((s == null ? "" : s).replaceAll("[^A-Za-z0-9 ._,()+\\-]", ""), 40);
        return t.isEmpty() ? "unknown" : t;
    }

    private static File dir(Application app) {
        return new File(app.getFilesDir(), "piko-crash");
    }

    private static boolean enabled() {
        try {
            return Boolean.TRUE.equals(Utils.getBooleanPref(Settings.LOG_CRASH));
        } catch (Throwable t) {
            return false;
        }
    }

    /** Called from Application.onCreate (via Updates.init). */
    static void init(Application app) {
        if (installed || app == null) return;
        installed = true;
        try {
            String appVersion = "";
            try {
                appVersion = app.getPackageManager().getPackageInfo(app.getPackageName(), 0).versionName;
            } catch (Throwable ignored) {
            }
            String head = Updates.current() + "\n" + appVersion + "\n" + Build.VERSION.RELEASE + "\n";
            File d = dir(app);
            Thread.UncaughtExceptionHandler prev = Thread.getDefaultUncaughtExceptionHandler();
            Thread.setDefaultUncaughtExceptionHandler((thread, e) -> {
                try {
                    d.mkdirs();
                    StringBuilder b = new StringBuilder(head).append("java\n").append(e.getClass().getName()).append('\n')
                            .append(String.valueOf(e.getMessage()).replace('\n', ' ')).append('\n');
                    Throwable t = e;
                    int n = 0;
                    while (t != null && n < 64) {
                        if (t != e) b.append("Caused by ").append(t.getClass().getName()).append('\n');
                        for (StackTraceElement f : t.getStackTrace()) {
                            if (++n > 64) break;
                            b.append(f).append('\n');
                        }
                        t = t.getCause() == t ? null : t.getCause();
                    }
                    try (OutputStream o = new FileOutputStream(new File(d, System.currentTimeMillis() + ".txt"))) {
                        o.write(b.toString().getBytes(StandardCharsets.UTF_8));
                    }
                } catch (Throwable ignored) {
                }
                if (prev != null) prev.uncaughtException(thread, e);
            });
            Thread send = new Thread(() -> {
                try {
                    Thread.sleep(10_000);
                    sendPending(d);
                } catch (Throwable ignored) {
                }
            }, "piko-crash");
            send.setDaemon(true);
            send.start();
        } catch (Throwable t) {
            PikoUtils.logger(t);
        }
    }

    static JSONObject build(String text) throws Exception {
        String[] lines = text.split("\n", -1);
        if (lines.length < 6 || !"java".equals(lines[3])) return null;
        JSONArray frames = new JSONArray();
        for (int i = 6; i < lines.length && frames.length() < 64; i++) {
            String f = scrub(cut(lines[i], 400), false).replaceAll("\\s+", " ").trim();
            if (!f.isEmpty()) frames.put(cut(f, 200));
        }
        String name = cut(scrub(cut(lines[4], 400), true), 120);
        return new JSONObject()
                .put("v", 1).put("platform", "android")
                .put("piko", safe(lines[0])).put("app", safe(lines[1])).put("os", safe(lines[2]))
                .put("device", safe(Build.MODEL)).put("kind", "java")
                .put("name", name.isEmpty() ? "unknown" : name)
                .put("reason", cut(scrub(cut(lines[5], 2000), true), 300))
                .put("frames", frames);
    }

    private static void sendPending(File d) {
        File[] files = d.listFiles((f, n) -> n.endsWith(".txt"));
        if (files == null || files.length == 0) return;
        Arrays.sort(files, (a, b) -> a.getName().compareTo(b.getName()));
        boolean on = enabled();
        long now = System.currentTimeMillis();
        List<File> todo = new ArrayList<>();
        for (File f : files) {
            if (!on || now - f.lastModified() > WEEK_MS) f.delete();
            else todo.add(f);
        }
        while (todo.size() > 5) todo.remove(0).delete();
        for (File f : todo) {
            try {
                JSONObject r = build(new String(Files.readAllBytes(f.toPath()), StandardCharsets.UTF_8));
                if (r == null) {
                    f.delete();
                    continue;
                }
                HttpURLConnection c = (HttpURLConnection) new URL(URL_).openConnection();
                c.setRequestMethod("POST");
                c.setConnectTimeout(15_000);
                c.setReadTimeout(15_000);
                c.setUseCaches(false);
                c.setDoOutput(true);
                c.setRequestProperty("Content-Type", "application/json");
                c.setRequestProperty("X-Piko-Crash", "1");
                c.setRequestProperty("User-Agent", "Piko");
                try (OutputStream o = c.getOutputStream()) {
                    o.write(r.toString().getBytes(StandardCharsets.UTF_8));
                }
                int code = c.getResponseCode();
                c.disconnect();
                if ((code >= 200 && code < 300) || (code >= 400 && code < 500 && code != 429)) f.delete();
            } catch (Throwable ignored) {
            }
        }
    }
}
