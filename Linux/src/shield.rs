//! The ad blocker's rules, in WebKit's content-blocker JSON. WebKit compiles
//! them once and enforces them in its own networking, before a request is
//! made. The lists are the Mac app's (Shield.swift, YouTubeAds.swift,
//! SoundCloudAds.swift); the Mac app's YouTube page script is youtube.js.

use serde_json::{json, Value};

/// Third parties whose only job is to watch or to sell. First-party requests
/// are untouched: a site's own scripts are the site.
const UNWANTED: &[&str] = &[
    "doubleclick.net", "googlesyndication.com", "googleadservices.com",
    "googletagservices.com", "google-analytics.com", "googletagmanager.com",
    "adservice.google.com", "amazon-adsystem.com", "adnxs.com", "adsrvr.org",
    "criteo.com", "criteo.net", "taboola.com", "outbrain.com",
    "rubiconproject.com", "pubmatic.com", "openx.net", "casalemedia.com",
    "smartadserver.com", "sharethrough.com", "indexww.com", "bidswitch.net",
    "33across.com", "teads.tv", "moatads.com", "adroll.com",
    "scorecardresearch.com", "quantserve.com", "chartbeat.com",
    "hotjar.com", "mouseflow.com", "fullstory.com", "clarity.ms",
    "mixpanel.com", "amplitude.com", "segment.com", "segment.io",
    "branch.io", "appsflyer.com", "adjust.com", "analytics.tiktok.com",
    "connect.facebook.net", "ads-twitter.com", "analytics.twitter.com",
    "intergient.com", "btloader.com", "ad-delivery.net", "mentorsticks.com",
    "dns-finder.com", "confiant-integrations.net", "cloudflareinsights.com",
    "smartclip.net", "imrworldwide.com",
];

/// The few slots that are reliably an advertisement and nothing else.
const SLOTS: &[&str] = &[
    ".adsbygoogle", "ins.adsbygoogle", "[id^=\"google_ads_\"]",
    "[id^=\"div-gpt-ad\"]", "[id^=\"taboola-\"]", "#taboola-below-article",
    "iframe[src*=\"doubleclick.net\"]", "iframe[src*=\"googlesyndication\"]",
    "iframe[src*=\"amazon-adsystem\"]",
    ".ad-slot", ".ad-slot-container", ".top-banner-ad-container",
    ".ad-leaderboard", ".ad-billboard", ".ad-giga", ".ad-mpu", ".ad-mrec",
    ".ad-unit", ".adunit", ".adslot", ".dfp-ad", ".gpt-ad", ".w_ad",
];

/// Slots with names too plain to hide everywhere, hidden only where EasyList hides them.
const SLOTS_BY_SITE: &[(&[&str], &str)] = &[
    (&["*as.com", "*elpais.com"], ".ad"),
    (&["*theguardian.com"], ".top-fronts-banner-ad-container"),
    (&["*independent.co.uk", "*the-independent.com"], "#billboard-wrapper"),
    (&["*cnn.com"], ".ad-slot-header__wrapper"),
    (&["*albumoftheyear.org"], ".headerAd, .homePageAdSquare"),
    (&["*reddit.com"], "shreddit-ad-post, shreddit-comments-page-ad, shreddit-sidebar-ad, shreddit-dynamic-ad-link, comment-tree-ad, .promotedlink"),
    (&["*soundcloud.com"], ".bannerAd"),
    (&["*youtube.com"], YOUTUBE_TILES),
];

const YOUTUBE_TILES: &str = "ytd-rich-item-renderer:has(> #content > ytd-ad-slot-renderer), \
ytd-rich-item-renderer:has(ytd-ad-slot-renderer), \
ytd-rich-section-renderer:has(> #content > ytd-statement-banner-renderer), \
ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, ytd-display-ad-renderer, \
ytd-promoted-sparkles-web-renderer, ytd-promoted-video-renderer, \
ytd-compact-promoted-video-renderer, ytd-search-pyv-renderer, \
ytd-banner-promo-renderer, ytd-statement-banner-renderer, \
ytd-video-masthead-ad-v3-renderer, #masthead-ad, \
ytd-companion-slot-renderer, ytd-action-companion-ad-renderer, \
ytd-player-legacy-desktop-watch-ads-renderer, \
ytm-rich-item-renderer:has(> ad-slot-renderer), ad-slot-renderer, \
ytm-promoted-sparkles-web-renderer, ytm-companion-ad-renderer";

/// Where YouTube's player reports ads and fetches them, never the video.
const YOUTUBE_PATHS: &[&str] = &[
    "/api/stats/ads", "/pagead/", "/ptracking", "/get_midroll_info",
    "/youtubei/v1/player/ad_break", "/pcs/activeview",
    "/api/stats/qoe\\?.*adformat=",
];

fn network_filter(domain: &str) -> String {
    // WebKit's canonical HTTP URLs end the host with a port or a slash.
    format!("^https?://([^/]+\\.)?{}[:/]", domain.replace('.', "\\."))
}

fn block(filter: String, sites: Option<&[&str]>, third_party: bool) -> Value {
    let mut trigger = json!({ "url-filter": filter });
    if let Some(sites) = sites {
        trigger["if-domain"] = json!(sites);
    }
    if third_party {
        trigger["load-type"] = json!(["third-party"]);
    }
    json!({ "trigger": trigger, "action": { "type": "block" } })
}

fn hide(selector: &str, sites: Option<&[&str]>) -> Value {
    let mut trigger = json!({ "url-filter": ".*" });
    if let Some(sites) = sites {
        trigger["if-domain"] = json!(sites);
    }
    json!({ "trigger": trigger, "action": { "type": "css-display-none", "selector": selector } })
}

pub fn rules() -> String {
    let youtube: &[&str] = &["*youtube.com", "*youtube-nocookie.com"];
    let soundcloud: &[&str] = &["*soundcloud.com"];
    let mut rules: Vec<Value> = UNWANTED.iter().map(|d| block(network_filter(d), None, true)).collect();
    rules.push(hide(&SLOTS.join(", "), None));
    rules.extend(YOUTUBE_PATHS.iter().map(|p| block(format!("^https?://([^/]+\\.)?youtube\\.com{p}"), None, false)));
    // Google's own ad paths and the video ads SDK, only from YouTube's pages:
    // other sites' players may need the SDK to play at all.
    rules.push(block("^https?://([^/]+\\.)?google\\.com/pagead/".into(), Some(youtube), false));
    rules.push(block("^https?://imasdk\\.googleapis\\.com/".into(), Some(youtube), false));
    // YouTube's own blocker test is let through on YouTube's pages only.
    rules.push(json!({
        "trigger": { "url-filter": "^https?://static\\.doubleclick\\.net/instream/ad_status\\.js", "if-domain": youtube },
        "action": { "type": "ignore-previous-rules" },
    }));
    // SoundCloud's audio ads come from its own API.
    rules.push(block("^https?://api-v2\\.soundcloud\\.com(:[0-9]+)?/audio-ads".into(), None, false));
    rules.push(block(network_filter("adswizz.com"), Some(soundcloud), false));
    rules.push(block(network_filter("htlbid.com"), Some(soundcloud), false));
    rules.extend(SLOTS_BY_SITE.iter().map(|(sites, selector)| hide(selector, Some(sites))));
    Value::Array(rules).to_string()
}

/// Whether a site the blocker was switched off for covers this host.
pub fn paused(sites: &[String], host: &str) -> bool {
    sites.iter().any(|site| host == site || host.ends_with(&format!(".{site}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_a_list() {
        let rules: Value = serde_json::from_str(&rules()).unwrap();
        let rules = rules.as_array().unwrap();
        assert!(rules.len() > UNWANTED.len());
        assert!(rules.iter().all(|r| r["trigger"]["url-filter"].is_string() && r["action"]["type"].is_string()));
        assert_eq!(rules[0]["trigger"]["url-filter"], "^https?://([^/]+\\.)?doubleclick\\.net[:/]");
    }

    #[test]
    fn pausing() {
        let off = vec!["example.com".to_string()];
        assert!(paused(&off, "example.com") && paused(&off, "shop.example.com"));
        assert!(!paused(&off, "notexample.com") && !paused(&[], "example.com"));
    }
}
