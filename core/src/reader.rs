//! Reader mode (Android: nativeFeatures/readerMode/ReaderModeTemplate + ReaderModeUtils): one
//! page for a thread unrolled by twitter-thread.com, built the same way for both apps. The page
//! keeps `{themeClassName}` for the app to fill (it is cached without it, as on Android); the
//! date and the labels come from the app (its language and time zone).

use serde_json::Value;

const CSS: &str = include_str!("../assets/reader.css");
pub const NO_CONTENT: &str = "<h3>No content specified</h3>";

/// The labels of the page, in the app's language (Piko strings).
#[derive(Default)]
pub struct Labels {
    pub grok_thread: String,
    pub grok_author: String,
    pub source: String,
    pub published: String,
    pub total_posts: String,
    pub copy_post: String,
}

impl Labels {
    pub fn from_json(v: &Value) -> Labels {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Labels {
            grok_thread: s("grokThread"),
            grok_author: s("grokAuthor"),
            source: s("source"),
            published: s("published"),
            total_posts: s("totalPosts"),
            copy_post: s("copyPost"),
        }
    }
}

/// Android's TextUtils.htmlEncode.
pub fn html_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&#39;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn grok_icon(slug: &str, text: &str) -> String {
    format!(
        "<a href=\"https://x.com/i/grok?text={slug}\" target=\"_blank\" rel=\"noopener\" class=\"grok-button\">\n\
<span class=\"grok-icon\">\n\
<svg width=\"18\" height=\"18\" viewBox=\"0 0 33 32\" fill=\"none\" xmlns=\"http://www.w3.org/2000/svg\" aria-label=\"Grok\">\n\
<path fill=\"#fff\" d=\"M12.745 20.54l10.97-8.19c.539-.4 1.307-.244 1.564.38 1.349 3.288.746 7.241-1.938 9.955-2.683 2.714-6.417 3.31-9.83 1.954l-3.728 1.745c5.347 3.697 11.84 2.782 15.898-1.324 3.219-3.255 4.216-7.692 3.284-11.693l.008.009c-1.351-5.878.332-8.227 3.782-13.031L33 0l-4.54 4.59v-.014L12.743 20.544zm-2.263 1.987c-3.837-3.707-3.175-9.446.1-12.755 2.42-2.449 6.388-3.448 9.852-1.979l3.72-1.737c-.67-.49-1.53-1.017-2.515-1.387-4.455-1.854-9.789-.931-13.41 2.728-3.483 3.523-4.579 8.94-2.697 13.561 1.405 3.454-.899 5.898-3.22 8.364C1.49 30.2.666 31.074 0 32l10.478-9.466\"/>\n\
</svg>\n\
</span>\n\
<span class=\"grok-text\">{text}</span>\n\
</a>\n"
    )
}

fn head() -> String {
    format!("<head><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" /><style>\n\n{CSS}\n\n</style></head>")
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A media or avatar URL for the page: https only (nothing else may load or run from it), HTML-escaped.
fn https_attr(url: &str) -> String {
    if url.starts_with("https://") { html_encode(url) } else { String::new() }
}

/// A post id for a link: digits only.
fn digits(id: &str) -> &str {
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) { id } else { "" }
}

fn title(thread: &Value, date: &str, l: &Labels) -> String {
    let id = digits(str_of(thread, "id"));
    let author = &thread["author"];
    let name = html_encode(str_of(author, "name"));
    let username = html_encode(str_of(author, "username"));
    let pic = https_attr(str_of(author, "profileImageUrl"));
    let date = html_encode(date);
    let link = format!("https://x.com/{username}/status/{id}");
    let total = thread.get("totalTweets").and_then(Value::as_i64).unwrap_or(0);
    format!(
        " <div class=\"author-block\">\n     <img src=\"{pic}\"alt=\"{name}\"/>\n     <div class=\"author-details\">\n         <span class=\"name\">{name}</span>\n         <a href=\"https://x.com/{username}\" target=\"_blank\">@{username}</a>\n    {gu}\n </div></div>\n <div class=\"news-header\">\n     <div class=\"news-meta\">\n{published}: {date} · {source}: <a href=\"{link}\" target=\"_blank\">X Thread</a>\n     </div>\n     <div class=\"news-meta\">\n{tot}: {total}\n     </div>\n     <div class=\"news-meta\">\n{gp}\n     </div>\n </div>\n",
        gu = grok_icon(&format!("@{username}"), &l.grok_author),
        gp = grok_icon(&link, &l.grok_thread),
        published = html_encode(&l.published),
        source = html_encode(&l.source),
        tot = html_encode(&l.total_posts),
    )
}

/// [t.co link of the media, its HTML]
fn media(video: bool, m: &Value) -> (String, String) {
    let tag = if !video {
        format!("<img src=\"{}\" alt=\"image.jpg\" /><br/>", https_attr(str_of(m, "src")))
    } else {
        let poster = https_attr(str_of(m, "posterUrl"));
        let url = https_attr(m["sources"][0]["url"].as_str().unwrap_or(""));
        format!("   <video controls poster=\"{poster}\"; width=\"320\">\n     <source src=\"{url}\" type=\"video/mp4\" />\n </video><br/>\n")
    };
    (str_of(m, "url").to_string(), format!("<div class=\"media\">{tag}</div><br/>"))
}

/// The post's text with its t.co links expanded, in one pass over the text (an expansion is never
/// searched again, so overlapping or empty entries cannot make it grow).
fn text_of(tweet: &Value) -> String {
    let text = str_of(tweet, "text");
    let mut pairs: Vec<(&str, &str)> = match tweet.get("urls") {
        Some(Value::Array(urls)) => urls.iter().map(|u| (str_of(u, "url"), str_of(u, "expandedUrl"))).filter(|(u, _)| !u.is_empty()).collect(),
        _ => Vec::new(),
    };
    if pairs.is_empty() {
        return text.to_string();
    }
    pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'scan: while !rest.is_empty() {
        for (url, expanded) in &pairs {
            if rest.starts_with(url) {
                out.push_str(expanded);
                rest = &rest[url.len()..];
                continue 'scan;
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn tweet_html(tweet: &Value, quoted: bool) -> String {
    // The media's t.co links leave the text before it is escaped; the media's own HTML comes after.
    let mut text = matches!(tweet.get("text"), Some(Value::String(_))).then(|| text_of(tweet));
    let mut media_html = String::new();
    for (key, video) in [("photos", false), ("media", true)] {
        if let Some(Value::Array(items)) = tweet.get(key) {
            for m in items {
                let (tco, html) = media(video, m);
                if let Some(t) = text.as_mut().filter(|_| !tco.is_empty()) {
                    *t = t.replace(&tco, "");
                }
                media_html += &html;
            }
        }
    }
    let mut content = text.map(|t| html_encode(&t) + "<br/>").unwrap_or_default() + &media_html;
    if let Some(q @ Value::Object(_)) = tweet.get("quoted") {
        content += &tweet_html(q, true);
    }
    if !quoted {
        return content;
    }
    let author = &tweet["author"];
    let name = html_encode(str_of(author, "name"));
    let username = html_encode(str_of(author, "username"));
    let id = digits(str_of(tweet, "id"));
    format!(
        "<div class=\"quoted-section\">\n     <span class=\"quoted-author\">{name} (@{username})</span><br/>\n     {content}\n<!--      <a href=\"https://x.com/{username}/status/{id}\" target=\"_blank\">Full quoted post</a>-->\n</div><br/>"
    )
}

fn footer(thread: &Value, l: &Labels) -> String {
    let id = digits(str_of(thread, "id"));
    format!(
        "<div class=\"article-footer\">\n{}\n    <a href=\"https://twitter-thread.com/t/{id}\" target=\"_blank\">twitter-thread.com</a>\n</div>\n",
        grok_icon(&format!("https://x.com/dummy/status/{id}"), &l.grok_thread)
    )
}

/// A page with just this content (an error, or NO_CONTENT).
pub fn page(content: &str) -> String {
    format!(
        " <html>\n   {}\n   <body class=\"{{themeClassName}}\">\n<div class=\"news-container\">\n{content}\n</div>\n   </body>\n </html>\n",
        head()
    )
}

/// The page for twitter-thread.com's answer (`{"thread": {...}}`); None when it has no thread.
/// The copy button calls Android's bridge or iOS's message handler, whichever the page has.
pub fn thread_page(answer: &[u8], date: &str, l: &Labels) -> Option<String> {
    let v: Value = serde_json::from_slice(answer).ok()?;
    let thread = v.get("thread").filter(|t| t.is_object())?;
    let id = str_of(thread, "id");
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut content = String::new();
    if let Some(Value::Array(tweets)) = thread.get("tweets") {
        for t in tweets {
            content += &tweet_html(t, false);
        }
    }
    let body = format!("{}\n{content}\n{}", title(thread, date, l), footer(thread, l));
    let script = format!(
        "<script type=\"text/javascript\">function copyText() {{   var textToCopy = 'https://x.com/r/status/{id}';   \
if (window.Android) Android.copyText(textToCopy);   \
else if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.piko) window.webkit.messageHandlers.piko.postMessage(textToCopy);}}</script>   </body>\n </html>\n"
    );
    let button = format!(
        "   <body class=\"{{themeClassName}}\">\n<div class=\"toggle-container\"  onclick=\"copyText()\">{}</div>",
        html_encode(&l.copy_post)
    );
    Some(
        page(&body)
            .replace("   </body>\n </html>\n", &script)
            .replace("   <body class=\"{themeClassName}\">\n", &button),
    )
}

/// The script run once the page is loaded: A-/A+ font size buttons and the reader options.
pub fn script(text_only: bool, hide_quoted: bool, no_grok: bool) -> String {
    let font = "if(document.getElementById('fontSizeControls')) return;var container = document.createElement('div');container.id = 'fontSizeControls';container.style.position = 'fixed';container.style.bottom = '10px';container.style.left = '50%';container.style.transform = 'translateX(-50%)';container.style.background = 'rgba(255,255,255,0.8)';container.style.padding = '8px 16px';container.style.borderRadius = '8px';container.style.zIndex = '9999';container.style.display = 'flex';container.style.gap = '10px';var decBtn = document.createElement('button');decBtn.innerText = 'A-';decBtn.style.fontSize = '25px';var incBtn = document.createElement('button');incBtn.innerText = 'A+';incBtn.style.fontSize = '25px';container.appendChild(decBtn);container.appendChild(incBtn);document.body.appendChild(container);var fontSize =100;decBtn.onclick = function() {  if(fontSize > 50) {    fontSize -= 10;    document.body.style.fontSize = fontSize + '%';  }};incBtn.onclick = function() {  if(fontSize < 200) {    fontSize += 10;    document.body.style.fontSize = fontSize + '%';  }};var isScrolling;window.addEventListener('scroll', function() {  container.style.display = 'none';  clearTimeout(isScrolling);  isScrolling = setTimeout(function() {    container.style.display = 'flex';  }, 1000);});";
    let prefs = format!(
        "if({hide_quoted}){{\nvar nodes = document.querySelectorAll(\".quoted-section\");\nnodes.forEach(n=>n.style.display='none');\n}}\nif({text_only}){{\nvar nodes = document.querySelectorAll(\".media\");\nnodes.forEach(n=>n.style.display='none');\n}}\nif({no_grok}){{\nvar nodes = document.querySelectorAll(\".grok-button\");\nnodes.forEach(n=>n.style.display='none');\n}}"
    );
    format!("(function() {{{font}{prefs}}})();")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_page_escapes_and_links() {
        let answer = br#"{"thread":{"id":"123","createdAt":1,"totalTweets":2,"author":{"name":"A <b>","username":"ab","profileImageUrl":"https://p/x.jpg"},
            "tweets":[{"id":"123","text":"hi <script> https://t.co/m https://t.co/u","urls":[{"url":"https://t.co/u","expandedUrl":"https://ex.am/ple"}],
              "photos":[{"url":"https://t.co/m","src":"https://pbs/1.jpg"}],
              "quoted":{"id":"9","text":"q","author":{"name":"Q","username":"qq"}}}]}}"#;
        let l = Labels { copy_post: "Copy".into(), published: "Published".into(), ..Labels::default() };
        let html = thread_page(answer, "Wed Dec 10, 2026", &l).unwrap();
        assert!(html.contains("A &lt;b&gt;"));
        assert!(html.contains("hi &lt;script&gt;  https://ex.am/ple<br/><div class=\"media\"><img src=\"https://pbs/1.jpg\""));
        assert!(html.contains("<span class=\"quoted-author\">Q (@qq)</span>"));
        assert!(html.contains("Published: Wed Dec 10, 2026"));
        assert!(html.contains("onclick=\"copyText()\">Copy</div>"));
        assert!(html.contains("https://x.com/r/status/123"));
        assert!(html.contains("{themeClassName}") || html.contains("toggle-container"));
        assert!(thread_page(br#"{"ok":false,"error":"thread not found"}"#, "", &l).is_none());
    }

    #[test]
    fn thread_page_resists_hostile_answers() {
        let answer = br#"{"thread":{"id":"5","author":{"name":"n","username":"u","profileImageUrl":"javascript:alert(1)"},
            "tweets":[{"id":"5","text":"a\" b","urls":[{"url":"","expandedUrl":"XX"},{"url":"a","expandedUrl":"aaaa"}],
              "photos":[{"url":"\"","src":"https://pbs/1.jpg"},{"url":"x","src":"data:text/html,1"}],
              "quoted":{"id":"9--><script>alert(1)</script>","text":"q","author":{"name":"Q","username":"qq"}}}]}}"#;
        let html = thread_page(answer, "<b>", &Labels::default()).unwrap();
        assert!(!html.contains("<script>alert"));
        assert!(!html.contains("javascript:") && !html.contains("data:text"));
        assert!(html.contains("<img src=\"https://pbs/1.jpg\""));
        assert!(html.contains("aaaa b<br/>"));
        assert!(html.contains("&lt;b&gt;"));
    }

    #[test]
    fn script_has_the_options() {
        let s = script(true, false, true);
        assert!(s.starts_with("(function() {") && s.contains("if(false){\nvar nodes = document.querySelectorAll(\".quoted-section\")"));
        assert!(s.contains("if(true){\nvar nodes = document.querySelectorAll(\".media\")"));
    }
}
