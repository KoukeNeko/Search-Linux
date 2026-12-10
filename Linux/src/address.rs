//! What you type is either a place or words to search for.
//! The rules are the Mac app's (Sources/Search/Address.swift, Engine.swift).

/// (id, name, template). The first is the default, as on the Mac.
pub const ENGINES: [(&str, &str, &str); 8] = [
    ("google", "Google", "https://www.google.com/search?q=%s"),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q=%s"),
    ("bing", "Bing", "https://www.bing.com/search?q=%s"),
    ("ecosia", "Ecosia", "https://www.ecosia.org/search?q=%s"),
    ("startpage", "Startpage", "https://www.startpage.com/sp/search?query=%s"),
    ("kagi", "Kagi", "https://kagi.com/search?q=%s"),
    ("brave", "Brave Search", "https://search.brave.com/search?q=%s"),
    ("qwant", "Qwant", "https://www.qwant.com/?q=%s"),
];

/// The address typed, or None when it is words.
pub fn url(typed: &str) -> Option<String> {
    let text = typed.trim();
    if text.is_empty() || text.contains(' ') {
        return None;
    }
    // Written with a scheme, it is taken at its word.
    if let Some(i) = text.find("://") {
        let scheme = text[..i].to_ascii_lowercase();
        return ["http", "https", "file", "about", "data"].contains(&scheme.as_str()).then(|| text.to_string());
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("about:") || lower.starts_with("data:") {
        return Some(text.to_string());
    }
    // Everything else has to look like a host before it gets a scheme put in
    // front of it. "hello world" is not a website, and neither is "todo".
    let head = text.split(['/', '?', '#']).next().unwrap_or("");
    if head.contains('@') {
        return None; // an email address
    }
    if head.starts_with("[::1]") {
        return Some(format!("http://{text}"));
    }
    let host = head.split(':').next().unwrap_or(head).to_lowercase();
    if !looks_like_host(&host) {
        return None;
    }
    // A local server almost never has a certificate.
    let local = host == "localhost" || host.ends_with(".localhost") || lan_name(&host) || host == "0.0.0.0" || private_range(&host);
    Some(format!("{}{text}", if local { "http://" } else { "https://" }))
}

/// The address selected words are, for the right-click menu's Go to (the Mac's SelectedAddress):
/// taken whole, with what prose puts around it taken off and one broken over lines joined; else
/// the one word in them written with its scheme, or localhost or a number address. Only http(s).
pub fn in_selection(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 2048 {
        return None;
    }
    let whole = |text: &str| -> Option<String> {
        let joined = if text.contains('\n') {
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            if lines.iter().any(|l| l.contains(' ')) {
                return None;
            }
            lines.concat()
        } else {
            text.to_string()
        };
        let candidate = trimmed(&joined);
        if candidate.is_empty() || candidate.contains(char::is_whitespace) {
            return None;
        }
        url(candidate).filter(|u| u.starts_with("http://") || u.starts_with("https://"))
    };
    whole(text).or_else(|| {
        let mut found: Vec<String> = text
            .split_whitespace()
            .filter(|w| {
                let head = trimmed(w).to_lowercase();
                let head = head.split(['/', ':']).next().unwrap_or("");
                w.contains("://") || head == "localhost" || octets(head).is_some()
            })
            .filter_map(whole)
            .collect();
        found.dedup();
        (found.len() == 1).then(|| found.remove(0))
    })
}

/// Quotes, brackets and sentence punctuation around an address, taken off its ends; a closing
/// bracket stays when the address opened one (en.wikipedia.org/wiki/Swift_(language)).
fn trimmed(text: &str) -> &str {
    const PAIRS: [(char, char); 9] = [('(', ')'), ('[', ']'), ('<', '>'), ('{', '}'), ('"', '"'), ('\'', '\''), ('“', '”'), ('‘', '’'), ('«', '»')];
    let count = |s: &str, c: char| s.chars().filter(|&x| x == c).count();
    let mut s = text;
    loop {
        let (Some(first), Some(last)) = (s.chars().next(), s.chars().last()) else { return s };
        let shorter = if s.chars().count() > 1 && PAIRS.iter().any(|&(o, c)| o == first && c == last) {
            &s[first.len_utf8()..s.len() - last.len_utf8()]
        } else if ".,;:!?".contains(last) || PAIRS.iter().any(|&(o, c)| c == last && if o == c { count(s, c) % 2 == 1 } else { count(s, c) > count(s, o) }) {
            &s[..s.len() - last.len_utf8()]
        } else if PAIRS.iter().any(|&(o, c)| o == first && if o == c { count(s, o) % 2 == 1 } else { count(s, o) > count(s, c) }) {
            &s[first.len_utf8()..]
        } else {
            return s;
        };
        s = shorter;
    }
}

fn lan_name(host: &str) -> bool {
    ["local", "lan", "home", "home.arpa", "localdomain", "internal"].iter().any(|s| host == *s || host.ends_with(&format!(".{s}")))
}

fn octets(host: &str) -> Option<Vec<u8>> {
    let parts: Vec<_> = host.split('.').map(|p| p.parse::<u8>().ok()).collect::<Option<_>>()?;
    (parts.len() == 4).then_some(parts)
}

fn private_range(host: &str) -> bool {
    octets(host).is_some_and(|o| o[0] == 10 || o[0] == 127 || (o[0] == 192 && o[1] == 168) || (o[0] == 172 && (16..=31).contains(&o[1])))
}

fn looks_like_host(host: &str) -> bool {
    if host == "localhost" || octets(host).is_some() {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|l| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_alphanumeric() || c == '-')) {
        return false;
    }
    // A dotted thing ending in letters is a domain, one ending in digits is a version number.
    let tld = labels[labels.len() - 1];
    tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic)
}

/// Where words go: the engine's address with the words in it. `custom` is the address
/// written in Settings for the engine "custom", Google's when it can't be used.
pub fn search(words: &str, engine: &str, custom: &str) -> String {
    let written = custom_engine(custom);
    let template = match ENGINES.iter().find(|e| e.0 == engine) {
        Some(e) => e.2,
        None if engine == "custom" && written.is_some() => written.as_deref().unwrap_or_default(),
        None => ENGINES[0].2,
    };
    template.replace("%s", &escape(words.trim()))
}

/// A custom engine's address as people bring it (the Mac's Engine.written): copied from
/// another browser with {searchTerms} where the words go, or typed without its https://.
/// None unless it is http(s), names a host, and has one %s outside it.
pub fn custom_engine(template: &str) -> Option<String> {
    let mut text = template.trim().replace("{searchTerms}", "%s");
    if !text.is_empty() && !text.contains("://") {
        text = format!("https://{text}");
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains("%s") && looks_like_host(host.split(':').next()?) && text.matches("%s").count() == 1).then_some(text)
}

/// Percent-encoded for a query: only letters, digits and -._~ as they are.
pub fn escape(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// "yt cats" with a keyword yt: its address, with the rest put in for %s.
pub fn keyword(typed: &str, keywords: &[(String, String)]) -> Option<String> {
    let (word, rest) = typed.trim().split_once(' ').unwrap_or((typed.trim(), ""));
    let (_, template) = keywords.iter().find(|(k, _)| k.eq_ignore_ascii_case(word))?;
    // Only to the web: a keyword never runs a javascript: or file: address.
    template.starts_with("http").then(|| template.replace("%s", &escape(rest.trim())))
}

/// The host of an address, lower case, or None when it has none.
// shortcut: no IPv6 literals or userinfo; use a URL parser if those ever matter.
pub fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?.split(':').next()?;
    (!host.is_empty() && !url.starts_with("file:")).then(|| host.to_lowercase())
}

/// A host as sites are remembered by: without a leading www.
pub fn site(url: &str) -> Option<String> {
    host(url).map(|h| h.strip_prefix("www.").unwrap_or(&h).to_string())
}

/// An address as the field shows it for editing: sent as it is, it goes back
/// to the same page.
pub fn editable(page: &str) -> String {
    let Some((_, short)) = page.split_once("://") else { return page.to_string() };
    let mut candidates = vec![short];
    if let Some(bare) = short.strip_suffix('/') {
        if !bare.contains('/') {
            candidates.insert(0, bare);
        }
    }
    for candidate in candidates {
        if let Some(back) = url(candidate) {
            if back == page || format!("{back}/") == page {
                return candidate.to_string();
            }
        }
    }
    page.to_string()
}

/// What the field shows at rest (the Mac's AddressLine): with Show only the site, a web page's
/// host without www.; anything else, and every page without it, as it is to edit.
pub fn at_rest(url: &str, site_only: bool) -> String {
    let web = url.starts_with("http://") || url.starts_with("https://");
    site(url).filter(|_| site_only && web).unwrap_or_else(|| editable(url))
}

/// The colour most of a strip of pixels is, its logos and links aside (the Mac's
/// Tab.commonColor): opaque pixels only, and a third of the strip at least. The pixels are as GDK
/// downloads them, B, G, R, A.
pub fn common_colour(pixels: &[u8]) -> Option<(u8, u8, u8)> {
    let mut counts: std::collections::HashMap<(u8, u8, u8), usize> = std::collections::HashMap::new();
    for px in pixels.chunks_exact(4).filter(|px| px[3] > 250) {
        *counts.entry((px[2], px[1], px[0])).or_default() += 1;
    }
    let (colour, n) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    (n * 3 >= pixels.len() / 4).then_some(colour)
}

/// Dark enough for light ink on it: under half its luminance, as the Mac's PageTint.
pub fn dark((r, g, b): (u8, u8, u8)) -> bool {
    0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b) < 127.5
}

/// What a tab says before the page has told us its title.
pub fn pretty(url: &str) -> String {
    let Some(host) = site(url) else { return url.to_string() };
    let path = url.split_once("://").map(|p| p.1).and_then(|r| r.find('/').map(|i| &r[i..])).unwrap_or("");
    if path.len() <= 1 { host } else { format!("{host}{path}") }
}

/// Copy Clean Link: the address without parameters that only say where a click
/// came from (the Mac app's CleanLink.swift). Unknown ones stay; a signed address is left whole.
pub fn clean(url: &str) -> String {
    const TRACKING: [&str; 15] = ["fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "twclid", "ttclid", "mc_eid", "igshid", "igsh", "_hsenc", "_hsmi", "mkt_tok"];
    const SIGNED: [&str; 4] = ["x-amz-signature", "x-goog-signature", "signature", "sig"];
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return url.to_string();
    }
    let (rest, fragment) = url.split_once('#').map_or((url, None), |(r, f)| (r, Some(f)));
    let Some((base, query)) = rest.split_once('?').filter(|(_, q)| !q.is_empty()) else { return url.to_string() };
    let host = host(url).unwrap_or_default();
    let name = |piece: &str| piece.split('=').next().unwrap_or("").replace('+', " ").to_lowercase();
    let pieces: Vec<&str> = query.split('&').collect();
    if pieces.iter().any(|p| SIGNED.contains(&name(p).as_str())) {
        return url.to_string();
    }
    let tracks = |n: &str| n.starts_with("utm_") || TRACKING.contains(&n) || (n == "si" && ["youtube.com", "youtu.be", "spotify.com"].iter().any(|s| host == *s || host.ends_with(&format!(".{s}"))));
    let kept: Vec<&str> = pieces.iter().copied().filter(|p| !tracks(&name(p))).collect();
    if kept.len() == pieces.len() {
        return url.to_string();
    }
    let mut out = base.to_string();
    if !kept.is_empty() {
        out = format!("{out}?{}", kept.join("&"));
    }
    if let Some(f) = fragment {
        out = format!("{out}#{f}");
    }
    out
}

/// The address without a name and password written into it (user:pass@), as History keeps it.
pub fn without_credentials(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_left_out() {
        assert_eq!(without_credentials("https://me:secret@example.com/a?b=c@d#e@f"), "https://example.com/a?b=c@d#e@f");
        assert_eq!(without_credentials("http://me@localhost:3000/"), "http://localhost:3000/");
        assert_eq!(without_credentials("https://a:b@c@example.com"), "https://example.com");
        assert_eq!(without_credentials("https://example.com/@me"), "https://example.com/@me");
        assert_eq!(without_credentials("mailto:a@b.c"), "mailto:a@b.c");
    }

    #[test]
    fn only_the_site() {
        assert_eq!(at_rest("https://www.github.com/rust-lang/rust/pull/1", true), "github.com");
        assert_eq!(at_rest("https://www.github.com/rust-lang/rust/pull/1", false), editable("https://www.github.com/rust-lang/rust/pull/1"));
        assert_eq!(at_rest("file:///home/a.txt", true), "file:///home/a.txt");
        assert_eq!(at_rest("", true), "");
    }

    #[test]
    fn a_strips_colour() {
        // Two pixels of white, one of a dark logo, all opaque: white.
        let white = [255, 255, 255, 255];
        let strip: Vec<u8> = [white, white, [10, 20, 30, 255]].concat();
        assert_eq!(common_colour(&strip), Some((255, 255, 255)));
        // B, G, R as GDK gives them.
        assert_eq!(common_colour(&[30, 20, 10, 255]), Some((10, 20, 30)));
        // No colour has a third, or none is opaque.
        let many: Vec<u8> = (0..4u8).flat_map(|i| [i, i, i, 255]).collect();
        assert_eq!(common_colour(&many), None);
        assert_eq!(common_colour(&[0, 0, 0, 0]), None);
        assert!(dark((36, 41, 47)) && !dark((246, 248, 250)));
    }

    #[test]
    fn keywords() {
        let k = vec![("yt".to_string(), "https://youtube.com/results?search_query=%s".to_string()), ("bad".to_string(), "javascript:%s".to_string())];
        assert_eq!(keyword("YT cats & dogs", &k).as_deref(), Some("https://youtube.com/results?search_query=cats%20%26%20dogs"));
        assert_eq!(keyword("bad x", &k), None);
        assert_eq!(keyword("ytx cats", &k), None);
    }

    #[test]
    fn clean_links() {
        assert_eq!(clean("https://a.example/p?id=3&utm_source=x&fbclid=y#top"), "https://a.example/p?id=3#top");
        assert_eq!(clean("https://a.example/p?utm_medium=z"), "https://a.example/p");
        assert_eq!(clean("https://youtu.be/abc?si=me"), "https://youtu.be/abc");
        assert_eq!(clean("https://other.example/?si=keep"), "https://other.example/?si=keep");
        assert_eq!(clean("https://s3.example/f?X-Amz-Signature=1&utm_source=x"), "https://s3.example/f?X-Amz-Signature=1&utm_source=x");
    }

    #[test]
    fn selected_addresses() {
        assert_eq!(in_selection("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(in_selection("(“example.com/docs”.)").as_deref(), Some("https://example.com/docs"));
        // A bare name in prose is left alone: Node.js is no website (the Mac asks a data detector).
        assert_eq!(in_selection("see example.com and Node.js"), None);
        assert_eq!(in_selection("en.wikipedia.org/wiki/Swift_(language)").as_deref(), Some("https://en.wikipedia.org/wiki/Swift_(language)"));
        assert_eq!(in_selection("https://exa\nmple.com/x").as_deref(), Some("https://example.com/x"));
        assert_eq!(in_selection("open localhost:3000/x now").as_deref(), Some("http://localhost:3000/x"));
        assert_eq!(in_selection("read https://a.example/b, then go").as_deref(), Some("https://a.example/b"));
        for none in ["hello world", "https://a.example and https://b.example", "mailto:me@example.com", "file:///etc/passwd", ""] {
            assert_eq!(in_selection(none), None, "{none}");
        }
    }

    #[test]
    fn places_and_words() {
        assert_eq!(url("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(url("example.com/a?b=1").as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(url("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(url("192.168.1.1").as_deref(), Some("http://192.168.1.1"));
        assert_eq!(url("printer.local").as_deref(), Some("http://printer.local"));
        assert_eq!(url("http://example.com").as_deref(), Some("http://example.com"));
        assert_eq!(url("about:blank").as_deref(), Some("about:blank"));
        for words in ["hello world", "todo", "1.2.3", "me@example.com", "javascript://x", ""] {
            assert_eq!(url(words), None, "{words}");
        }
    }

    #[test]
    fn searching() {
        assert_eq!(search("a b&c", "google", ""), "https://www.google.com/search?q=a%20b%26c");
        assert_eq!(search("貓", "duckduckgo", ""), "https://duckduckgo.com/?q=%E8%B2%93");
        assert_eq!(search("x", "nonsense", ""), "https://www.google.com/search?q=x");
        assert_eq!(search("x y", "custom", "search.example.org/?q={searchTerms}"), "https://search.example.org/?q=x%20y");
        assert_eq!(search("x", "custom", "not an address %s"), "https://www.google.com/search?q=x");
        assert_eq!(search("x", "custom", "https://%s.example.org/"), "https://www.google.com/search?q=x");
        assert_eq!(custom_engine("http://localhost:8888/search?q=%s").as_deref(), Some("http://localhost:8888/search?q=%s"));
    }

    #[test]
    fn showing() {
        assert_eq!(editable("https://example.com/"), "example.com");
        assert_eq!(editable("https://example.com/a"), "example.com/a");
        assert_eq!(editable("http://example.com/"), "http://example.com/");
        assert_eq!(editable("http://localhost:3000/"), "localhost:3000");
        assert_eq!(pretty("https://www.example.com/"), "example.com");
        assert_eq!(pretty("https://www.example.com/a/b"), "example.com/a/b");
        assert_eq!(site("https://WWW.Example.com:8080/x").as_deref(), Some("example.com"));
        assert_eq!(host("file:///tmp/a.html"), None);
    }
}
