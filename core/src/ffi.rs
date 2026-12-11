//! C surface for the iOS tweak (`include/piko_core.h`): the same calls as the
//! Android JNI surface, over `api`. Strings are UTF-8, NUL-terminated; every
//! string or buffer the core returns is freed with `piko_free_string` /
//! `piko_free_bytes`. No call can unwind into the app: a panic answers the
//! "nothing to do" value.

use std::ffi::{c_char, CStr, CString};

use crate::api;
use crate::engine::Screen;

unsafe fn str_arg<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

fn give(s: Option<String>) -> *mut c_char {
    match s.and_then(|s| CString::new(s).ok()) {
        Some(c) => c.into_raw(),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_free_string(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_free_bytes(p: *mut u8, len: usize) {
    if !p.is_null() {
        // Handed out as a boxed slice (exact length = the allocation's layout).
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_init(db_path: *const c_char) {
    api::guard((), || {
        if let Some(p) = unsafe { str_arg(db_path) } {
            api::init(p);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_update_config(json: *const c_char) {
    api::guard((), || {
        if let Some(j) = unsafe { str_arg(json) } {
            api::update_config(j);
        }
    })
}

/// kind: 0 other, 1 bookmarks, 2 profile (handle and/or id).
#[unsafe(no_mangle)]
pub extern "C" fn piko_set_screen(kind: i32, handle: *const c_char, id: i64) {
    api::guard((), || api::set_screen(kind, unsafe { str_arg(handle) }, id))
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_set_open_posts(ids: *const i64, n: usize) {
    api::guard((), || {
        let ids = if ids.is_null() || n == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(ids, n) } };
        api::set_open_posts(ids);
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_follower_count() -> i32 {
    api::guard(0, api::follower_count)
}

/// Hands a rewrite's result to C: `*out_body` / `*out_len` (free with
/// `piko_free_bytes`) and `*out_effects` (free with `piko_free_string`).
fn hand_out(
    result: (Option<Vec<u8>>, Option<String>),
    out_body: *mut *mut u8,
    out_len: *mut usize,
    out_effects: *mut *mut c_char,
) -> i32 {
    let (new_body, effects) = result;
    if !out_effects.is_null() {
        unsafe { *out_effects = give(effects) };
    }
    match new_body {
        Some(v) if !out_body.is_null() && !out_len.is_null() => {
            give_vec(v, out_body, out_len);
            1
        }
        _ => 0,
    }
}

fn clear_outs(out_body: *mut *mut u8, out_effects: *mut *mut c_char) {
    if !out_body.is_null() {
        unsafe { *out_body = std::ptr::null_mut() };
    }
    if !out_effects.is_null() {
        unsafe { *out_effects = std::ptr::null_mut() };
    }
}

/// One pass over a response body. Returns 1 when the body changed: `*out_body`
/// / `*out_len` then hold the new body (free with `piko_free_bytes`). Side
/// effects (JSON, see `api::side_effects_json`) go to `*out_effects` when not
/// NULL (free with `piko_free_string`); NULL when there are none.
#[unsafe(no_mangle)]
pub extern "C" fn piko_rewrite(
    body: *const u8,
    len: usize,
    out_body: *mut *mut u8,
    out_len: *mut usize,
    out_effects: *mut *mut c_char,
) -> i32 {
    clear_outs(out_body, out_effects);
    if body.is_null() || len == 0 {
        return 0;
    }
    api::guard(0, || {
        let bytes = unsafe { std::slice::from_raw_parts(body, len) };
        hand_out(api::rewrite(bytes), out_body, out_len, out_effects)
    })
}

/// `piko_rewrite` for one GraphQL request: `url` is the request URL (its
/// operation names the screen: a profile timeline, bookmarks, a conversation
/// whose focal post muting never hides), `variables` its variables JSON or NULL.
#[unsafe(no_mangle)]
pub extern "C" fn piko_rewrite_request(
    url: *const c_char,
    variables: *const c_char,
    body: *const u8,
    len: usize,
    out_body: *mut *mut u8,
    out_len: *mut usize,
    out_effects: *mut *mut c_char,
) -> i32 {
    clear_outs(out_body, out_effects);
    if body.is_null() || len == 0 {
        return 0;
    }
    api::guard(0, || {
        let bytes = unsafe { std::slice::from_raw_parts(body, len) };
        let url = unsafe { str_arg(url) }.unwrap_or("");
        hand_out(api::rewrite_request(url, unsafe { str_arg(variables) }, bytes), out_body, out_len, out_effects)
    })
}

/// 0 keep, 1 hide, 2 no verdict.
#[unsafe(no_mangle)]
pub extern "C" fn piko_verdict(entry_id: *const c_char) -> i32 {
    api::guard(2, || unsafe { str_arg(entry_id) }.map_or(2, api::verdict))
}

/// The country decision for a handle: NULL keep, "" unknown (a lookup is
/// queued), else the reason. `screen_kind` < 0: the current screen.
#[unsafe(no_mangle)]
pub extern "C" fn piko_country_hide_reason(
    handle: *const c_char,
    screen_kind: i32,
    profile: *const c_char,
    profile_id: i64,
) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || {
        let Some(h) = (unsafe { str_arg(handle) }) else { return std::ptr::null_mut() };
        let screen: Option<Screen> =
            (screen_kind >= 0).then(|| api::screen_of(screen_kind, unsafe { str_arg(profile) }, profile_id));
        give(api::country_hide_reason_on(h, screen))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_country_of(handle: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(unsafe { str_arg(handle) }.and_then(api::country_of)))
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_flag_for(country: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(unsafe { str_arg(country) }.and_then(api::flag_for)))
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_region_kind(country: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(unsafe { str_arg(country) }.and_then(api::region_kind)))
}

/// Muting's hide reason for a post (text and id) at render time, or NULL.
#[unsafe(no_mangle)]
pub extern "C" fn piko_muted_reason(text: *const c_char, id: i64) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(api::muted_reason(unsafe { str_arg(text) }, id)))
}

/// X's (or the shared cache's) answer for a handle: `source` 0 = X, 1 = cache.
/// `country` NULL = it knows none. Returns whether the stored country changed.
#[unsafe(no_mangle)]
pub extern "C" fn piko_store_put(handle: *const c_char, country: *const c_char, accurate: bool, source: i32) -> bool {
    api::guard(false, || {
        let Some(h) = (unsafe { str_arg(handle) }) else { return false };
        api::store_put(h, unsafe { str_arg(country) }, accurate, source == 1)
    })
}

/// Whether a handle should be asked about now: `source` 0 = X, 1 = shared cache.
#[unsafe(no_mangle)]
pub extern "C" fn piko_store_needs(handle: *const c_char, source: i32, now_ms: i64) -> bool {
    api::guard(false, || unsafe { str_arg(handle) }.is_some_and(|h| api::store_needs(h, source == 1, now_ms)))
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_store_mark_asked(handle: *const c_char, source: i32, at_ms: i64) {
    api::guard((), || {
        if let Some(h) = unsafe { str_arg(handle) } {
            api::store_mark_asked(h, source == 1, at_ms);
        }
    })
}

// ---------------------------------------------------------------------- //
// Voice notes (voice.rs): the app decodes and encodes, the core cuts.
// ---------------------------------------------------------------------- //

fn give_vec<T>(v: Vec<T>, out: *mut *mut T, out_len: *mut usize) {
    let mut v = v.into_boxed_slice();
    unsafe {
        *out_len = v.len();
        *out = v.as_mut_ptr();
    }
    std::mem::forget(v);
}

/// Loads the Silero VAD v6 weights (`silero_vad_v6.bin`) once; true when the model is ready.
#[unsafe(no_mangle)]
pub extern "C" fn piko_voice_load(weights: *const u8, len: usize) -> bool {
    api::guard(false, || {
        if weights.is_null() {
            return false;
        }
        crate::voice::Vad::shared(unsafe { std::slice::from_raw_parts(weights, len) }).is_some()
    })
}

/// The parts of a note to keep, as start/end pairs in seconds (`*out_len` doubles; free with
/// `piko_free_doubles`). False when the model is not loaded.
#[unsafe(no_mangle)]
pub extern "C" fn piko_voice_plan(pcm: *const f32, n: usize, rate: u32, out: *mut *mut f64, out_len: *mut usize) -> bool {
    api::guard(false, || {
        if pcm.is_null() || out.is_null() || out_len.is_null() || rate == 0 {
            return false;
        }
        let pcm = unsafe { std::slice::from_raw_parts(pcm, n) };
        let Some(keep) = crate::voice::plan_keep(pcm, rate) else { return false };
        give_vec(keep.into_iter().flatten().collect(), out, out_len);
        true
    })
}

/// `audio` with only the kept parts (start/end pairs in seconds), crossfaded. Writes the samples
/// (`piko_free_floats`) and, per part kept, {source start, source end, start in the result}
/// (`piko_free_doubles`).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn piko_voice_splice(
    audio: *const f32, n: usize, rate: u32, kept: *const f64, kept_len: usize,
    out: *mut *mut f32, out_len: *mut usize, segments: *mut *mut f64, segments_len: *mut usize,
) -> bool {
    api::guard(false, || {
        if audio.is_null() || out.is_null() || out_len.is_null() || segments.is_null() || segments_len.is_null() || rate == 0 {
            return false;
        }
        let audio = unsafe { std::slice::from_raw_parts(audio, n) };
        let kept: Vec<[f64; 2]> = if kept.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(kept, kept_len) }.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
        };
        let mut segs = Vec::new();
        let pcm = crate::voice::splice(audio, rate, &kept, &mut segs);
        give_vec(pcm, out, out_len);
        give_vec(segs.into_iter().flatten().collect(), segments, segments_len);
        true
    })
}

/// `pcm` at another sample rate (torchaudio's resample; `piko_free_floats`).
#[unsafe(no_mangle)]
pub extern "C" fn piko_voice_resample(pcm: *const f32, n: usize, from: u32, to: u32, out: *mut *mut f32, out_len: *mut usize) -> bool {
    api::guard(false, || {
        if pcm.is_null() || out.is_null() || out_len.is_null() || from == 0 || to == 0 {
            return false;
        }
        give_vec(crate::voice::resample(unsafe { std::slice::from_raw_parts(pcm, n) }, from, to), out, out_len);
        true
    })
}

/// `pcm` without its background noise (DeepFilterNet3, native/pikodf: the network Android runs), same rate
/// and length (`piko_free_floats`). False when this build has no denoiser, on an error, or past `budget_ms`
/// (0 = no limit). `info` (optional, `piko_free_string`) gets the timings or the error, for the log.
#[unsafe(no_mangle)]
pub extern "C" fn piko_voice_denoise(
    pcm: *const f32, n: usize, rate: u32, budget_ms: u32, out: *mut *mut f32, out_len: *mut usize, info: *mut *mut c_char,
) -> bool {
    if !info.is_null() {
        unsafe { *info = std::ptr::null_mut() };
    }
    let say = move |s: String| {
        if !info.is_null() {
            unsafe { *info = CString::new(s).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut()) };
        }
    };
    if pcm.is_null() || out.is_null() || out_len.is_null() || rate == 0 || n == 0 {
        return false;
    }
    #[cfg(feature = "denoise")]
    {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let deadline = (budget_ms > 0).then(|| start + Duration::from_millis(budget_ms as u64));
        let pcm = unsafe { std::slice::from_raw_parts(pcm, n) };
        let run = || {
            // one network per note: nothing stays in memory between notes (as on Android)
            let dfn = pikodf::Dfn::new(pikodf::Backend::Soniqo);
            let mut tm = pikodf::Timing::default();
            pikodf::denoise_note(&dfn, pcm, rate as usize, deadline, &mut tm).map(|y| (y, tm))
        };
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
            Ok(Ok((y, tm))) => {
                say(format!(
                    "{:.1} s in {} ms (resample {:.0}, load {:.0}, features {:.0}, network {:.0}, filter {:.0} ms)",
                    n as f64 / rate as f64, start.elapsed().as_millis(), tm.resample * 1e3, tm.load * 1e3,
                    tm.features * 1e3, tm.network * 1e3, tm.filter * 1e3
                ));
                give_vec(y, out, out_len);
                true
            }
            Ok(Err(e)) => {
                say(format!("failed after {} ms: {e:#}", start.elapsed().as_millis()));
                false
            }
            Err(_) => {
                say("panic".into());
                false
            }
        }
    }
    #[cfg(not(feature = "denoise"))]
    {
        let _ = budget_ms;
        say("no denoiser in this build".into());
        false
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_free_floats(p: *mut f32, len: usize) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn piko_free_doubles(p: *mut f64, len: usize) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
    }
}

/// Reader mode's page for twitter-thread.com's answer, or NULL when it has no thread. `date` is the
/// thread's date as the app shows it; `labels` a JSON object of the page's labels (reader::Labels).
#[unsafe(no_mangle)]
pub extern "C" fn piko_reader_page(answer: *const u8, len: usize, date: *const c_char, labels: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || {
        if answer.is_null() {
            return std::ptr::null_mut();
        }
        let body = unsafe { std::slice::from_raw_parts(answer, len) };
        let labels = unsafe { str_arg(labels) }
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .map(|v| crate::reader::Labels::from_json(&v))
            .unwrap_or_default();
        give(crate::reader::thread_page(body, unsafe { str_arg(date) }.unwrap_or(""), &labels))
    })
}

/// Reader mode's page holding only `text` (escaped), as for an error; NULL text = "No content specified".
#[unsafe(no_mangle)]
pub extern "C" fn piko_reader_message(text: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || {
        let content = match unsafe { str_arg(text) } {
            Some(t) => crate::reader::html_encode(t),
            None => crate::reader::NO_CONTENT.to_string(),
        };
        give(Some(crate::reader::page(&content)))
    })
}

/// The script reader mode runs on its page (font size buttons and the reader options).
#[unsafe(no_mangle)]
pub extern "C" fn piko_reader_script(text_only: bool, hide_quoted: bool, no_grok: bool) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(Some(crate::reader::script(text_only, hide_quoted, no_grok))))
}

/// Advanced search's query (Android's AdvancedSearch.query) from the form's fields as JSON
/// (see core/src/search.rs); "" when nothing was filled in.
#[unsafe(no_mangle)]
pub extern "C" fn piko_advanced_search_query(fields: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(Some(crate::search::query(unsafe { str_arg(fields) }.unwrap_or("")))))
}

/// "Mute" in the text selection menu (core/src/muted.rs): the selection as a muted word ("" when
/// nothing is left of it).
#[unsafe(no_mangle)]
pub extern "C" fn piko_mute_clean(selection: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || give(Some(crate::muted::clean_selection(unsafe { str_arg(selection) }.unwrap_or("")))))
}

/// The muted words setting with `word` added, or NULL when it is there already.
#[unsafe(no_mangle)]
pub extern "C" fn piko_mute_add(list: *const c_char, word: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || {
        give(crate::muted::add_word(unsafe { str_arg(list) }.unwrap_or(""), unsafe { str_arg(word) }.unwrap_or("")))
    })
}

/// The muted words setting without `word`.
#[unsafe(no_mangle)]
pub extern "C" fn piko_mute_remove(list: *const c_char, word: *const c_char) -> *mut c_char {
    api::guard(std::ptr::null_mut(), || {
        give(Some(crate::muted::remove_word(unsafe { str_arg(list) }.unwrap_or(""), unsafe { str_arg(word) }.unwrap_or(""))))
    })
}
