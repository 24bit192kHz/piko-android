//! JNI surface for `app.morphe.extension.twitter.core.PikoCore`. Only compiled
//! for Android; the rest of the crate builds and tests on any host.


use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jbyteArray, jint, jlong, jstring};
use jni::JNIEnv;

use crate::country_db::CountryDb;
use crate::engine::CountryDecision;

use crate::api::{self, core, guard};

fn take_string<'a>(env: &mut JNIEnv<'a>, s: JString<'a>) -> Option<String> {
    env.get_string(&s).ok().map(|j| j.to_string_lossy().into_owned())
}

fn give_string(env: &mut JNIEnv, s: &str) -> Option<jstring> {
    env.new_string(s).ok().map(|j| j.into_raw())
}

// ---------------------------------------------------------------------- //
// JNI exports (app.morphe.extension.twitter.core.PikoCore)
// ---------------------------------------------------------------------- //

/// Opens the country database (the same `piko_countries.db` file the Java
/// original used) and makes it the engine's store.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nInit<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    db_path: JString<'local>,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let Some(path) = take_string(&mut env, db_path) else { return };
        let Ok(db) = CountryDb::open(&path) else { return };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        if engine.db.is_none() {
            engine.db = Some(db);
        }
    }))
}

/// A new settings snapshot from the Java side.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nUpdateConfig<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    json: JString<'local>,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let Some(json) = take_string(&mut env, json) else { return };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        engine.config = engine.config.overlay(json.as_bytes());
    }))
}

/// One pass over a raw response. Returns the side-effect JSON as bytes, or
/// null when the response held nothing to do.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nPreParse<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    body: JByteArray<'local>,
    length: jint,
) -> jbyteArray {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        // A direct view of the body while the pass runs (no JNI calls inside).
        let elements = match unsafe { env.get_array_elements(&body, jni::objects::ReleaseMode::NoCopyBack) } {
            Ok(elements) => elements,
            Err(_) => return std::ptr::null_mut(),
        };
        let bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(elements.as_ptr() as *const u8, (length.max(0) as usize).min(elements.len()))
        };
        let result: Option<Vec<u8>> = {
            let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
            let fx = engine.pre_parse(bytes);
            drop(elements);
            api::side_effects_json(&fx).map(String::into_bytes)
        };
        match result {
            Some(json) => match env.byte_array_from_slice(&json) {
                Ok(arr) => arr.into_raw(),
                Err(_) => std::ptr::null_mut(),
            },
            None => std::ptr::null_mut(),
        }
    }))
}

/// 0 = keep the entry, 1 = hide it, 2 = no verdict (the Java path decides).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nVerdict<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    entry_id: JString<'local>,
) -> jint {
    guard(2, std::panic::AssertUnwindSafe(move || {
        let Some(id) = take_string(&mut env, entry_id) else { return 2 };
        let engine = core().read().unwrap_or_else(|e| e.into_inner());
        match engine.verdicts.get(&id) {
            Some(false) => 0,
            Some(true) => 1,
            None => 2,
        }
    }))
}

/// The country hide reason for a handle: null when the author is not blocked,
/// the empty string when the country is unknown (the Java side requests a
/// lookup then), else the reason.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nCountryHideReason<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
) -> jstring {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return std::ptr::null_mut() };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.country_decision(Some(&handle)) {
            CountryDecision::Hide(reason) => {
                give_string(&mut env, &reason).unwrap_or(std::ptr::null_mut())
            }
            CountryDecision::Keep => std::ptr::null_mut(),
            CountryDecision::Unknown => give_string(&mut env, "").unwrap_or(std::ptr::null_mut()),
        }
    }))
}

/// The known country of a handle (for the flag decoration), or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nCountryOf<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
) -> jstring {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return std::ptr::null_mut() };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        let country = engine.db.as_mut().and_then(|db| db.country(&handle));
        match country {
            Some(c) => give_string(&mut env, &c).unwrap_or(std::ptr::null_mut()),
            None => std::ptr::null_mut(),
        }
    }))
}

/// The flag emoji for a country name (or the EU flag for a European region).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nFlagFor<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    country: JString<'local>,
) -> jstring {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(country) = take_string(&mut env, country) else { return std::ptr::null_mut() };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.countries.flag_for(&country) {
            Some(f) => give_string(&mut env, &f).unwrap_or(std::ptr::null_mut()),
            None => std::ptr::null_mut(),
        }
    }))
}

/// The region kind for an account that hides its country, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nRegionKind<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    country: JString<'local>,
) -> jstring {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(country) = take_string(&mut env, country) else { return std::ptr::null_mut() };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.countries.region_kind(&country) {
            Some(k) => give_string(&mut env, &k).unwrap_or(std::ptr::null_mut()),
            None => std::ptr::null_mut(),
        }
    }))
}

// --- CountryStore facade (the Java class keeps its exact public API) --- //

/// `CountryStore.putFromX`: X's own answer. Returns whether the known country
/// changed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStorePutFromX<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    country: JString<'local>,
    accurate: jni::sys::jboolean,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return 0 };
        let country = take_string(&mut env, country);
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.db.as_mut() {
            Some(db) => db.put_from_x(&handle, country.as_deref(), accurate != 0) as jni::sys::jboolean,
            None => 0,
        }
    }))
}

/// `CountryStore.putFromCloud`: the shared cache's answer.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStorePutFromCloud<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    country: JString<'local>,
    accurate: jni::sys::jboolean,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return 0 };
        let country = take_string(&mut env, country);
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.db.as_mut() {
            Some(db) => {
                db.put_from_cloud(&handle, country.as_deref(), accurate != 0) as jni::sys::jboolean
            }
            None => 0,
        }
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreMarkXAsked<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        if let Some(db) = engine.db.as_mut() {
            db.mark_x_asked(&handle);
        }
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreMarkContributed<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    country: JString<'local>,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return };
        let country = take_string(&mut env, country).unwrap_or_default();
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        if let Some(db) = engine.db.as_mut() {
            db.mark_contributed(&handle, &country);
        }
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreNeedsCloud<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    now: jlong,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return 0 };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.db.as_mut() {
            Some(db) => db.needs_cloud(&handle, now) as jni::sys::jboolean,
            None => 0,
        }
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreNeedsX<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    now: jlong,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return 0 };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        match engine.db.as_mut() {
            Some(db) => db.needs_x(&handle, now) as jni::sys::jboolean,
            None => 0,
        }
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreCount(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let engine = core().read().unwrap_or_else(|e| e.into_inner());
        engine.db.as_ref().map(|db| db.count()).unwrap_or(0)
    }))
}

/// `CountryStore.get`: the record as JSON
/// (`{"co":…,"src":…,"acc":…,"cq":…,"xq":…,"xa":…,"ct":…,"cco":…}`), or null
/// when the handle was never seen.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreGet<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
) -> jstring {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(handle) = take_string(&mut env, handle) else { return std::ptr::null_mut() };
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = engine.db.as_mut().and_then(|db| db.get(&handle)) else {
            return std::ptr::null_mut();
        };
        let mut out = String::with_capacity(96);
        out.push_str("{\"co\":");
        json_opt(&rec.country, &mut out);
        out.push_str(",\"src\":");
        json_opt(&rec.source, &mut out);
        out.push_str(",\"acc\":");
        // A JSON boolean: Android's optBoolean reads an integer 0 as missing (its default, true).
        out.push_str(if rec.accurate { "true" } else { "false" });
        out.push(',');
        out.push_str("\"cq\":");
        out.push_str(&rec.cloud_asked_at.to_string());
        out.push(',');
        out.push_str("\"xq\":");
        out.push_str(&rec.x_asked_at.to_string());
        out.push(',');
        out.push_str("\"xa\":");
        out.push_str(&rec.x_answered_at.to_string());
        out.push(',');
        out.push_str("\"ct\":");
        out.push_str(&rec.contributed_at.to_string());
        out.push_str(",\"cco\":");
        json_opt(&rec.contributed_country, &mut out);
        out.push('}');
        give_string(&mut env, &out).unwrap_or(std::ptr::null_mut())
    }))
}

fn json_opt(s: &Option<String>, out: &mut String) {
    match s {
        Some(s) => out.push_str(&serde_json::Value::String(s.clone()).to_string()),
        None => out.push_str("null"),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreClear(
    _env: JNIEnv,
    _class: JClass,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        if let Some(db) = engine.db.as_mut() {
            db.clear();
        }
    }))
}

// --- Shared state with the Java fallback path --- //

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nIsHidden(
    _env: JNIEnv,
    _class: JClass,
    id: jlong,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        engine.is_hidden(id) as jni::sys::jboolean
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nQuotedOf(
    _env: JNIEnv,
    _class: JClass,
    id: jlong,
) -> jlong {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        engine.quoted_of(id).unwrap_or(0)
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nRememberHidden(
    _env: JNIEnv,
    _class: JClass,
    id: jlong,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        engine.remember_hidden(id);
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nRememberQuote(
    _env: JNIEnv,
    _class: JClass,
    id: jlong,
    quoted_id: jlong,
) {
    guard((), std::panic::AssertUnwindSafe(move || {
        let mut engine = core().write().unwrap_or_else(|e| e.into_inner());
        engine.remember_quote(id, quoted_id);
    }))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nIsQuoteMuted(
    _env: JNIEnv,
    _class: JClass,
    quoted_id: jlong,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let engine = core().read().unwrap_or_else(|e| e.into_inner());
        engine.is_quote_muted(quoted_id) as jni::sys::jboolean
    }))
}

// ---------------------------------------------------------------------- //
// The screen, open posts, followers and muting (shared with iOS through api)
// ---------------------------------------------------------------------- //

/// The screen the next responses are read for: 0 other, 1 bookmarks, 2 profile.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nSetScreen<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    kind: jint,
    handle: JString<'local>,
    id: jlong,
) {
    guard((), move || {
        let handle = if handle.is_null() { None } else { take_string(&mut env, handle) };
        api::set_screen(kind, handle.as_deref(), id);
    })
}

/// The posts whose own page is open (ids, comma-separated).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nSetOpenPosts<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    csv: JString<'local>,
) {
    guard((), move || {
        let csv = take_string(&mut env, csv).unwrap_or_default();
        let ids: Vec<i64> = csv.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        api::set_open_posts(&ids);
    })
}

/// Followers known before the core kept them (comma-separated handles).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nAddFollowers<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    csv: JString<'local>,
) -> jni::sys::jboolean {
    guard(0, move || take_string(&mut env, csv).is_some_and(|c| api::add_followers(&c)) as jni::sys::jboolean)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nFollowerCount(
    _env: JNIEnv,
    _class: JClass,
) -> jint {
    guard(0, api::follower_count)
}

/// The country decision on a given screen (a row's own screen): null keep, "" unknown, else the reason.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nCountryHideReasonOn<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    kind: jint,
    profile: JString<'local>,
    profile_id: jlong,
) -> jstring {
    guard(std::ptr::null_mut(), move || {
        let Some(h) = take_string(&mut env, handle) else { return std::ptr::null_mut() };
        let profile = if profile.is_null() { None } else { take_string(&mut env, profile) };
        let screen = (kind >= 0).then(|| api::screen_of(kind, profile.as_deref(), profile_id));
        match api::country_hide_reason_on(&h, screen) {
            Some(r) => give_string(&mut env, &r).unwrap_or(std::ptr::null_mut()),
            None => std::ptr::null_mut(),
        }
    })
}

/// Muting's hide reason for a post at render time, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nMutedReason<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    text: JString<'local>,
    id: jlong,
) -> jstring {
    guard(std::ptr::null_mut(), move || {
        let text = if text.is_null() { None } else { take_string(&mut env, text) };
        match api::muted_reason(text.as_deref(), id) {
            Some(r) => give_string(&mut env, &r).unwrap_or(std::ptr::null_mut()),
            None => std::ptr::null_mut(),
        }
    })
}

/// X answered at `at` (an error answer is retried after an hour).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nStoreMarkXAskedAt<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: JString<'local>,
    at: jlong,
) {
    guard((), move || {
        if let Some(h) = take_string(&mut env, handle) {
            api::store_mark_asked(&h, false, at);
        }
    })
}

// ---------------------------------------------------------------------- //
// Voice notes (voice.rs): Android decodes and encodes, the core cuts.
// ---------------------------------------------------------------------- //

fn take_floats(env: &mut JNIEnv, a: &jni::objects::JFloatArray) -> Option<Vec<f32>> {
    let n = env.get_array_length(a).ok()? as usize;
    let mut v = vec![0f32; n];
    env.get_float_array_region(a, 0, &mut v).ok()?;
    Some(v)
}

fn take_doubles(env: &mut JNIEnv, a: &jni::objects::JDoubleArray) -> Option<Vec<f64>> {
    let n = env.get_array_length(a).ok()? as usize;
    let mut v = vec![0f64; n];
    env.get_double_array_region(a, 0, &mut v).ok()?;
    Some(v)
}

fn give_floats(env: &mut JNIEnv, v: &[f32]) -> jni::sys::jfloatArray {
    match env.new_float_array(v.len() as i32) {
        Ok(a) if env.set_float_array_region(&a, 0, v).is_ok() => a.into_raw(),
        _ => std::ptr::null_mut(),
    }
}

fn give_doubles(env: &mut JNIEnv, v: &[f64]) -> jni::sys::jdoubleArray {
    match env.new_double_array(v.len() as i32) {
        Ok(a) if env.set_double_array_region(&a, 0, v).is_ok() => a.into_raw(),
        _ => std::ptr::null_mut(),
    }
}

/// Loads the Silero VAD v6 weights once; true when the model is ready.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nVoiceLoad<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    weights: JByteArray<'local>,
) -> jni::sys::jboolean {
    guard(0, std::panic::AssertUnwindSafe(move || {
        let Ok(bytes) = env.convert_byte_array(&weights) else { return 0 };
        crate::voice::Vad::shared(&bytes).is_some() as jni::sys::jboolean
    }))
}

/// The parts of a note to keep, as start/end pairs in seconds, or null before nVoiceLoad.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nVoicePlan<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    pcm: jni::objects::JFloatArray<'local>,
    rate: jint,
) -> jni::sys::jdoubleArray {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(pcm) = take_floats(&mut env, &pcm) else { return std::ptr::null_mut() };
        if rate <= 0 {
            return std::ptr::null_mut();
        }
        match crate::voice::plan_keep(&pcm, rate as u32) {
            Some(keep) => give_doubles(&mut env, &keep.into_iter().flatten().collect::<Vec<_>>()),
            None => std::ptr::null_mut(),
        }
    }))
}

/// The kept parts of `audio` crossfaded. `segments` (3 doubles per kept pair) gets, per part kept,
/// {source start, source end, start in the result}; unused slots stay NaN.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nVoiceSplice<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    audio: jni::objects::JFloatArray<'local>,
    rate: jint,
    kept: jni::objects::JDoubleArray<'local>,
    segments: jni::objects::JDoubleArray<'local>,
) -> jni::sys::jfloatArray {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let (Some(audio), Some(kept)) = (take_floats(&mut env, &audio), take_doubles(&mut env, &kept)) else {
            return std::ptr::null_mut();
        };
        if rate <= 0 {
            return std::ptr::null_mut();
        }
        let kept: Vec<[f64; 2]> = kept.chunks_exact(2).map(|c| [c[0], c[1]]).collect();
        let mut segs = Vec::new();
        let out = crate::voice::splice(&audio, rate as u32, &kept, &mut segs);
        if !segments.is_null() {
            let mut flat = vec![f64::NAN; kept.len() * 3];
            for (i, s) in segs.iter().enumerate() {
                flat[i * 3..i * 3 + 3].copy_from_slice(s);
            }
            let _ = env.set_double_array_region(&segments, 0, &flat);
        }
        give_floats(&mut env, &out)
    }))
}

/// `pcm` at another sample rate (torchaudio's resample).
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_morphe_extension_twitter_core_PikoCore_nVoiceResample<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    pcm: jni::objects::JFloatArray<'local>,
    from: jint,
    to: jint,
) -> jni::sys::jfloatArray {
    guard(std::ptr::null_mut(), std::panic::AssertUnwindSafe(move || {
        let Some(pcm) = take_floats(&mut env, &pcm) else { return std::ptr::null_mut() };
        if from <= 0 || to <= 0 {
            return std::ptr::null_mut();
        }
        let out = crate::voice::resample(&pcm, from as u32, to as u32);
        give_floats(&mut env, &out)
    }))
}
