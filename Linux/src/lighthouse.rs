//! Lighthouse (the Mac's DevToolsShared/Lighthouse.swift, LighthouseRun.swift, SpeedIndex.swift):
//! the tab's page audited for performance, accessibility, best practices and SEO. Lighthouse itself
//! is a Node program that drives Chrome over its debugging protocol, so it can't run here; this is
//! the Mac's own version of a subset of its audits, over what the page scripts read
//! (lighthouse-*.js, in a world of their own) and the main document's answer. The categories,
//! weights, score curves, titles and the report's JSON follow Lighthouse's, so a report reads, and
//! exports, the same way.
//!
//! Adapted from Lighthouse (Apache License 2.0, Copyright Google LLC): the audit ids, titles and
//! descriptions, the category weights (core/config/default-config.js), the metric score curves
//! (core/audits/metrics/*.js), the log-normal scoring (core/lib/statistics.js and
//! core/audits/audit.js) and the LHR's shape. The Speed Index follows Speedline's histogram method
//! (https://github.com/paulirish/speedline, MIT, Copyright (c) Pierre-Marie Dartus).
//!
//! Navigation loads the page again from a blank one, as Lighthouse does, with the load observer
//! in for that load only, the view photographed about every 16 ms for the Speed Index; once it has
//! settled the metrics are read, then the page. Snapshot reads the page as it is. Mobile scores
//! against Lighthouse's mobile curves and, unless the device toolbar is already up, lays the page
//! out at Lighthouse's phone (Moto G Power, 412 × 823) for the run. The only request of its own is
//! robots.txt, for SEO: a session of its own with no cookies, through Search's proxy.

use crate::{Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::glib::translate::IntoGlib;
use gtk::{gdk, gio, glib};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webkit::prelude::*;

const WORLD: &str = "search-lighthouse";
const VERSION: &str = "12.0.0";
const NOTE: &str = "Search's own implementation of a subset of Lighthouse's audits, run on WebKitGTK; not Lighthouse itself.";

pub const CATEGORIES: [(&str, &str); 4] = [("performance", "Performance"), ("accessibility", "Accessibility"), ("best-practices", "Best Practices"), ("seo", "SEO")];

const GROUPS: [(&str, &str); 17] = [
    ("metrics", "Metrics"), ("load-opportunities", "Opportunities"), ("diagnostics", "Diagnostics"),
    ("a11y-names-labels", "Names and labels"), ("a11y-aria", "ARIA"), ("a11y-color-contrast", "Contrast"),
    ("a11y-navigation", "Navigation"), ("a11y-language", "Internationalization and localization"),
    ("a11y-tables-lists", "Tables and lists"), ("a11y-best-practices", "Best practices"),
    ("best-practices-trust-safety", "Trust and Safety"), ("best-practices-ux", "User Experience"),
    ("best-practices-browser-compat", "Browser Compatibility"), ("best-practices-general", "General"),
    ("seo-mobile", "Mobile Friendly"), ("seo-content", "Content Best Practices"), ("seo-crawl", "Crawling and Indexing"),
];

/// An audit: id, title, failure title, description, (category, weight, group) refs, and whether
/// it needs the load (Navigation only).
type Entry = (&'static str, &'static str, &'static str, &'static str, &'static [(&'static str, f64, &'static str)], bool);

const PERF: &str = "performance";
const A11Y: &str = "accessibility";
const BP: &str = "best-practices";
const SEO: &str = "seo";

static ENTRIES: &[Entry] = &[
    ("first-contentful-paint", "First Contentful Paint", "First Contentful Paint", "First Contentful Paint marks the time at which the first text or image is painted.", &[(PERF, 10.0, "metrics")], true),
    ("largest-contentful-paint", "Largest Contentful Paint", "Largest Contentful Paint", "Largest Contentful Paint marks the time at which the largest text or image is painted.", &[(PERF, 25.0, "metrics")], true),
    ("total-blocking-time", "Total Blocking Time", "Total Blocking Time", "Sum of all time periods between FCP and the end of the load, when task length exceeded 50ms, expressed in milliseconds. Measured here from gaps in a timer loop, as WebKit has no long task entries.", &[(PERF, 30.0, "metrics")], true),
    ("cumulative-layout-shift", "Cumulative Layout Shift", "Cumulative Layout Shift", "Cumulative Layout Shift measures the movement of visible elements within the viewport. Estimated here by comparing element boxes, as WebKit has no layout shift entries.", &[(PERF, 25.0, "metrics")], true),
    ("speed-index", "Speed Index", "Speed Index", "Speed Index shows how quickly the contents of a page are visibly populated.", &[(PERF, 10.0, "metrics")], true),
    ("render-blocking-resources", "Eliminate render-blocking resources", "Eliminate render-blocking resources", "Resources are blocking the first paint of your page. Consider delivering critical JS/CSS inline and deferring all non-critical JS/styles.", &[(PERF, 0.0, "load-opportunities")], false),
    ("uses-text-compression", "Enable text compression", "Enable text compression", "Text-based resources should be served with compression (gzip, deflate or brotli) to minimize total network bytes.", &[(PERF, 0.0, "load-opportunities")], false),
    ("modern-image-formats", "Serve images in modern formats", "Serve images in modern formats", "Image formats like WebP and AVIF often provide better compression than PNG or JPEG, which means faster downloads and less data consumption.", &[(PERF, 0.0, "load-opportunities")], false),
    ("uses-responsive-images", "Properly size images", "Properly size images", "Serve images that are appropriately-sized to save cellular data and improve load time.", &[(PERF, 0.0, "load-opportunities")], false),
    ("offscreen-images", "Defer offscreen images", "Defer offscreen images", "Consider lazy-loading offscreen and hidden images after all critical resources have finished loading to lower time to interactive.", &[(PERF, 0.0, "load-opportunities")], false),
    ("server-response-time", "Initial server response time was short", "Reduce initial server response time", "Keep the server response time for the main document short because all other requests depend on it.", &[(PERF, 0.0, "diagnostics")], true),
    ("redirects", "Avoid multiple page redirects", "Avoid multiple page redirects", "Redirects introduce additional delays before the page can be loaded.", &[(PERF, 0.0, "diagnostics")], true),
    ("total-byte-weight", "Avoids enormous network payloads", "Avoid enormous network payloads", "Large network payloads cost users real money and are highly correlated with long load times.", &[(PERF, 0.0, "diagnostics")], false),
    ("dom-size", "Avoids an excessive DOM size", "Avoid an excessive DOM size", "A large DOM will increase memory usage, cause longer style calculations, and produce costly layout reflows.", &[(PERF, 0.0, "diagnostics")], false),
    ("unsized-images", "Image elements have explicit `width` and `height`", "Image elements do not have explicit `width` and `height`", "Set an explicit width and height on image elements to reduce layout shifts and improve CLS.", &[(PERF, 0.0, "diagnostics")], false),
    ("lcp-lazy-loaded", "Largest Contentful Paint image was not lazily loaded", "Largest Contentful Paint image was lazily loaded", "Above-the-fold images that are lazily loaded render later in the page lifecycle, which can delay the largest contentful paint.", &[(PERF, 0.0, "diagnostics")], true),
    ("image-alt", "Image elements have `[alt]` attributes", "Image elements do not have `[alt]` attributes", "Informative elements should aim for short, descriptive alternate text. Decorative elements can be ignored with an empty alt attribute.", &[(A11Y, 10.0, "a11y-names-labels"), (SEO, 1.0, "seo-content")], false),
    ("input-image-alt", "`<input type=\"image\">` elements have `[alt]` text", "`<input type=\"image\">` elements do not have `[alt]` text", "When an image is being used as an `<input>` button, providing alternative text can help screen reader users understand the purpose of the button.", &[(A11Y, 10.0, "a11y-names-labels")], false),
    ("button-name", "Buttons have an accessible name", "Buttons do not have an accessible name", "When a button doesn't have an accessible name, screen readers announce it as \"button\", making it unusable for users who rely on screen readers.", &[(A11Y, 10.0, "a11y-names-labels")], false),
    ("link-name", "Links have a discernible name", "Links do not have a discernible name", "Link text (and alternate text for images, when used as links) that is discernible, unique, and focusable improves the navigation experience for screen reader users.", &[(A11Y, 7.0, "a11y-names-labels")], false),
    ("label", "Form elements have associated labels", "Form elements do not have associated labels", "Labels ensure that form controls are announced properly by assistive technologies, like screen readers.", &[(A11Y, 7.0, "a11y-names-labels")], false),
    ("select-name", "Select elements have associated label elements.", "Select elements do not have associated label elements.", "Form elements without effective labels can create frustrating experiences for screen reader users.", &[(A11Y, 7.0, "a11y-names-labels")], false),
    ("frame-title", "`<frame>` or `<iframe>` elements have a title", "`<frame>` or `<iframe>` elements do not have a title", "Screen reader users rely on frame titles to describe the contents of frames.", &[(A11Y, 7.0, "a11y-names-labels")], false),
    ("document-title", "Document has a `<title>` element", "Document doesn't have a `<title>` element", "The title gives screen reader users an overview of the page, and search engine users rely on it heavily to determine if a page is relevant to their search.", &[(A11Y, 7.0, "a11y-names-labels"), (SEO, 1.0, "seo-content")], false),
    ("aria-valid-attr", "`[aria-*]` attributes are valid and not misspelled", "`[aria-*]` attributes are not valid or misspelled", "Assistive technologies, like screen readers, can't interpret ARIA attributes with invalid names.", &[(A11Y, 10.0, "a11y-aria")], false),
    ("aria-roles", "`[role]` values are valid", "`[role]` values are not valid", "ARIA roles must have valid values in order to perform their intended accessibility functions.", &[(A11Y, 7.0, "a11y-aria")], false),
    ("aria-hidden-body", "`[aria-hidden=\"true\"]` is not present on the document `<body>`", "`[aria-hidden=\"true\"]` is present on the document `<body>`", "Assistive technologies, like screen readers, work inconsistently when `aria-hidden=\"true\"` is set on the document `<body>`.", &[(A11Y, 10.0, "a11y-aria")], false),
    ("duplicate-id-aria", "ARIA IDs are unique", "ARIA IDs are not unique", "The value of an ARIA ID must be unique to prevent other instances from being overlooked by assistive technologies.", &[(A11Y, 10.0, "a11y-aria")], false),
    ("color-contrast", "Background and foreground colors have a sufficient contrast ratio", "Background and foreground colors do not have a sufficient contrast ratio", "Low-contrast text is difficult or impossible for many users to read.", &[(A11Y, 7.0, "a11y-color-contrast")], false),
    ("heading-order", "Heading elements appear in a sequentially-descending order", "Heading elements are not in a sequentially-descending order", "Properly ordered headings that do not skip levels convey the semantic structure of the page, making it easier to navigate and understand when using assistive technologies.", &[(A11Y, 3.0, "a11y-navigation")], false),
    ("tabindex", "No element has a `[tabindex]` value greater than 0", "Some elements have a `[tabindex]` value greater than 0", "A value greater than 0 implies an explicit navigation ordering. Although technically valid, this often creates frustrating experiences for users who rely on assistive technologies.", &[(A11Y, 7.0, "a11y-navigation")], false),
    ("landmark-one-main", "Document has a main landmark.", "Document does not have a main landmark.", "One main landmark helps screen reader users navigate a web page.", &[(A11Y, 3.0, "a11y-best-practices")], false),
    ("html-has-lang", "`<html>` element has a `[lang]` attribute", "`<html>` element does not have a `[lang]` attribute", "If a page doesn't specify a `lang` attribute, a screen reader assumes that the page is in the default language that the user chose when setting up the screen reader.", &[(A11Y, 7.0, "a11y-language")], false),
    ("html-lang-valid", "`<html>` element has a valid value for its `[lang]` attribute", "`<html>` element does not have a valid value for its `[lang]` attribute", "Specifying a valid BCP 47 language helps screen readers announce text properly.", &[(A11Y, 7.0, "a11y-language")], false),
    ("list", "Lists contain only `<li>` elements and script supporting elements", "Lists do not contain only `<li>` elements and script supporting elements", "Screen readers have a specific way of announcing lists. Ensuring proper list structure aids screen reader output.", &[(A11Y, 7.0, "a11y-tables-lists")], false),
    ("listitem", "List items (`<li>`) are contained within `<ul>`, `<ol>` or `<menu>` parent elements", "List items (`<li>`) are not contained within `<ul>`, `<ol>` or `<menu>` parent elements", "Screen readers require list items (`<li>`) to be contained within a parent `<ul>`, `<ol>` or `<menu>` to be announced properly.", &[(A11Y, 7.0, "a11y-tables-lists")], false),
    ("meta-viewport", "`[user-scalable=\"no\"]` is not used in the `<meta name=\"viewport\">` element and the `[maximum-scale]` attribute is not less than 5.", "`[user-scalable=\"no\"]` is used in the `<meta name=\"viewport\">` element or the `[maximum-scale]` attribute is less than 5.", "Disabling zooming is problematic for users with low vision who rely on screen magnification to properly see the contents of a web page.", &[(A11Y, 10.0, "a11y-best-practices")], false),
    ("meta-refresh", "The document does not use `<meta http-equiv=\"refresh\">`", "The document uses `<meta http-equiv=\"refresh\">`", "Users do not expect a page to refresh automatically, and doing so will move focus back to the top of the page.", &[(A11Y, 10.0, "a11y-best-practices")], false),
    ("is-on-https", "Uses HTTPS", "Does not use HTTPS", "All sites should be protected with HTTPS, even ones that don't handle sensitive data.", &[(BP, 5.0, "best-practices-trust-safety")], false),
    ("image-aspect-ratio", "Displays images with correct aspect ratio", "Displays images with incorrect aspect ratio", "Image display dimensions should match natural aspect ratio.", &[(BP, 1.0, "best-practices-ux")], false),
    ("doctype", "Page has the HTML doctype", "Page lacks the HTML doctype, thus triggering quirks-mode", "Specifying a doctype prevents the browser from switching to quirks-mode.", &[(BP, 1.0, "best-practices-browser-compat")], false),
    ("charset", "Properly defines charset", "Charset declaration is missing or occurs too late in the HTML", "A character encoding declaration is required.", &[(BP, 1.0, "best-practices-browser-compat")], false),
    ("errors-in-console", "No browser errors logged to the console", "Browser errors were logged to the console", "Errors indicate unresolved problems. Counted here from the errors the page threw and the resources that failed to load.", &[(BP, 1.0, "best-practices-general")], true),
    ("viewport", "Has a `<meta name=\"viewport\">` tag with `width` or `initial-scale`", "Does not have a `<meta name=\"viewport\">` tag with `width` or `initial-scale`", "A `<meta name=\"viewport\">` not only optimizes your app for mobile screen sizes, but also prevents a 300 millisecond delay to user input.", &[(SEO, 1.0, "seo-mobile")], false),
    ("meta-description", "Document has a meta description", "Document does not have a meta description", "Meta descriptions may be included in search results to concisely summarize page content.", &[(SEO, 1.0, "seo-content")], false),
    ("http-status-code", "Page has successful HTTP status code", "Page has unsuccessful HTTP status code", "Pages with unsuccessful HTTP status codes may not be indexed properly.", &[(SEO, 1.0, "seo-crawl")], false),
    ("link-text", "Links have descriptive text", "Links do not have descriptive text", "Descriptive link text helps search engines understand your content.", &[(SEO, 1.0, "seo-content")], false),
    ("crawlable-anchors", "Links are crawlable", "Links are not crawlable", "Search engines may use `href` attributes on links to crawl websites. Ensure that the `href` attribute of anchor elements links to an appropriate destination.", &[(SEO, 1.0, "seo-crawl")], false),
    ("is-crawlable", "Page isn't blocked from indexing", "Page is blocked from indexing", "Search engines are unable to include your pages in search results if they don't have permission to crawl them.", &[(SEO, 4.043478260869565, "seo-crawl")], false),
    ("robots-txt", "robots.txt is valid", "robots.txt is not valid", "If your robots.txt file is malformed, crawlers may not be able to understand how you want your website to be crawled or indexed.", &[(SEO, 1.0, "seo-crawl")], false),
    ("hreflang", "Document has a valid `hreflang`", "Document doesn't have a valid `hreflang`", "hreflang links tell search engines what version of a page they should list in search results for a given language or region.", &[(SEO, 1.0, "seo-content")], false),
    ("canonical", "Document has a valid `rel=canonical`", "Document does not have a valid `rel=canonical`", "Canonical links suggest which URL should be shown in search results.", &[(SEO, 1.0, "seo-content")], false),
];

fn entry(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.0 == id)
}

/// A category's audits: id, weight, group.
fn refs(category: &str) -> Vec<(&'static str, f64, &'static str)> {
    ENTRIES.iter().flat_map(|e| e.4.iter().filter(|r| r.0 == category).map(|r| (e.0, r.1, r.2))).collect()
}

fn category_title(id: &str) -> &'static str {
    CATEGORIES.iter().find(|c| c.0 == id).map_or("", |c| c.1)
}

/// A metric's control points, the value scoring 0.9 and the median, 0.5.
fn curve(id: &str, mobile: bool) -> Option<(f64, f64)> {
    Some(match id {
        "first-contentful-paint" if mobile => (1_800.0, 3_000.0),
        "first-contentful-paint" => (934.0, 1_600.0),
        "speed-index" if mobile => (3_387.0, 5_800.0),
        "speed-index" => (1_311.0, 2_300.0),
        "largest-contentful-paint" if mobile => (2_500.0, 4_000.0),
        "largest-contentful-paint" => (1_200.0, 2_400.0),
        "total-blocking-time" if mobile => (200.0, 600.0),
        "total-blocking-time" => (150.0, 350.0),
        "cumulative-layout-shift" => (0.1, 0.25),
        _ => return None,
    })
}

/// Abramowitz & Stegun 7.1.26, as Lighthouse's erf.
pub fn erf(x: f64) -> f64 {
    let value = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * value);
    let y = t * (0.254829592 + t * (-0.284496736 + t * (1.421413741 + t * (-1.453152027 + t * 1.061405429))));
    if x == 0.0 { 0.0 } else { x.signum() * (1.0 - y * (-value * value).exp()) }
}

/// The share of a log-normal distribution above `value`: 0.9 at p10, 0.5 at the median; above
/// 0.9 nudged up, then floored to two places.
pub fn score(value: f64, p10: f64, median: f64) -> f64 {
    if median <= 0.0 || p10 <= 0.0 || p10 >= median {
        return 0.0;
    }
    if value <= 0.0 {
        return 1.0;
    }
    let standardized = (value / median).ln() * 0.9061938024368232 / -(p10 / median).ln();
    let mut percentile = ((1.0 - erf(standardized)) / 2.0).clamp(0.0, 1.0);
    if percentile > 0.9 {
        percentile += 0.05 * (percentile - 0.9);
    }
    (percentile * 100.0).floor() / 100.0
}

/// byte-efficiency-audit.js scoreForWastedMs.
fn wasted(ms: f64) -> f64 {
    if ms <= 0.0 { 1.0 } else if ms < 300.0 { 0.9 } else if ms < 750.0 { 0.65 } else { 0.0 }
}

pub fn weighted(entries: &[(Option<f64>, f64)]) -> Option<f64> {
    let (mut total, mut weights) = (0.0, 0.0);
    for (score, weight) in entries {
        if let (Some(score), true) = (score, *weight > 0.0) {
            total += score * weight;
            weights += weight;
        }
    }
    (weights > 0.0).then(|| total / weights)
}

/// One row of an audit's details; a node is [snippet, selector, label].
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Item {
    node: Option<[String; 3]>,
    url: Option<String>,
    text: Option<String>,
    bytes: Option<f64>,
    ms: Option<f64>,
}

fn text_item(text: impl Into<String>) -> Item {
    Item { text: Some(text.into()), ..Item::default() }
}

fn node(raw: &Value) -> Option<[String; 3]> {
    let s = |i: usize| raw[i].as_str().unwrap_or("").to_string();
    raw[0].as_str().map(|_| [s(0), s(1), s(2)])
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Audit {
    id: String,
    score: Option<f64>,
    /// numeric, binary, notApplicable, informative or error.
    display: &'static str,
    value: Option<f64>,
    unit: Option<&'static str>,
    display_value: Option<String>,
    items: Vec<Item>,
    /// Why it couldn't be measured, or what to know about the result.
    explanation: Option<String>,
    savings_ms: Option<f64>,
    savings_bytes: Option<f64>,
}

impl Audit {
    fn new(id: &str, display: &'static str) -> Audit {
        Audit { id: id.into(), display, ..Audit::default() }
    }

    fn explained(mut self, why: impl Into<String>) -> Audit {
        self.explanation = Some(why.into());
        self
    }

    fn passed(&self) -> bool {
        self.score.unwrap_or(0.0) >= 0.9
    }

    fn scored(&self) -> bool {
        (self.display == "numeric" || self.display == "binary") && self.score.is_some()
    }

    fn metric(&self) -> bool {
        curve(&self.id, false).is_some()
    }

    fn title(&self) -> &str {
        match entry(&self.id) {
            Some(e) if self.passed() || self.display == "notApplicable" => e.1,
            Some(e) => e.2,
            None => &self.id,
        }
    }
}

fn binary(id: &str, passed: bool, items: Vec<Item>, explanation: Option<String>) -> Audit {
    Audit { score: Some(if passed { 1.0 } else { 0.0 }), items: if passed { Vec::new() } else { items }, explanation, ..Audit::new(id, "binary") }
}

pub struct Report {
    url: String,
    fetched: glib::DateTime,
    navigation: bool,
    mobile: bool,
    categories: Vec<&'static str>,
    audits: BTreeMap<String, Audit>,
    user_agent: String,
    viewport: (f64, f64),
    dpr: f64,
    warnings: Vec<String>,
    duration: f64,
}

impl Report {
    fn score(&self, category: &str) -> Option<f64> {
        // Snapshot mode has no load, so no Performance score: Lighthouse shows how many of its
        // audits passed instead.
        if category == PERF && !self.navigation {
            return None;
        }
        weighted(&refs(category).iter().map(|r| (self.audits.get(r.0).filter(|a| a.scored()).and_then(|a| a.score), r.1)).collect::<Vec<_>>())
    }

    fn audits_in(&self, category: &str) -> Vec<&Audit> {
        refs(category).iter().filter_map(|r| self.audits.get(r.0)).collect()
    }

    fn fraction(&self, category: &str) -> (usize, usize) {
        let scored: Vec<_> = self.audits_in(category).into_iter().filter(|a| a.scored()).collect();
        (scored.iter().filter(|a| a.passed()).count(), scored.len())
    }
}

/// The main document's answer, as the audits need it.
pub struct Response {
    status: u32,
    content_type: String,
    robots_tag: String,
}

/// What a run read, for the audits.
pub struct Input {
    navigation: bool,
    mobile: bool,
    page: Value,
    metrics: Option<Value>,
    speed_index: Option<f64>,
    response: Option<Response>,
    /// robots.txt's status and text.
    robots: Option<(u32, String)>,
}

pub fn report(input: &Input, categories: &[&'static str], fetched: glib::DateTime) -> Report {
    let mut audits = BTreeMap::new();
    for e in ENTRIES.iter().filter(|e| e.4.iter().any(|r| categories.contains(&r.0))) {
        if e.5 && !input.navigation {
            continue;
        }
        audits.insert(e.0.to_string(), audit(e.0, input));
    }
    let page = &input.page;
    let mut warnings = Vec::new();
    if input.navigation && input.speed_index.is_none() {
        warnings.push("Speed Index needs the page on screen while it loads.".to_string());
    }
    Report {
        url: page["url"].as_str().unwrap_or("").into(),
        fetched,
        navigation: input.navigation,
        mobile: input.mobile,
        categories: categories.to_vec(),
        audits,
        user_agent: page["userAgent"].as_str().unwrap_or("").into(),
        viewport: (page["width"].as_f64().unwrap_or(0.0), page["height"].as_f64().unwrap_or(0.0)),
        dpr: page["dpr"].as_f64().filter(|d| d.is_finite() && *d > 0.0).unwrap_or(1.0),
        warnings,
        duration: 0.0,
    }
}

fn host(url: &str) -> String {
    glib::Uri::parse(url, glib::UriFlags::NONE).ok().and_then(|u| u.host()).map(|h| h.to_lowercase()).unwrap_or_default()
}

/// The same host, or the same last two labels (a lenient reading of a registrable domain: enough
/// to tell another site's canonical apart).
fn same_site(a: &str, b: &str) -> bool {
    let tail = |h: &str| h.rsplit('.').take(2).collect::<Vec<_>>().join(".");
    a == b || (a.contains('.') && tail(a) == tail(b))
}

/// A BCP 47 tag, as far as its shape goes.
/// shortcut: the shape only, not ISO 639's list of languages as the Mac checks; add the list if a made-up code must fail.
pub fn valid_language(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let first = parts.next().unwrap_or("");
    ((2..=3).contains(&first.len()) || first.len() == 8) && first.chars().all(|c| c.is_ascii_alphabetic()) && parts.all(|p| (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn audit(id: &str, input: &Input) -> Audit {
    let page = &input.page;
    let metrics = input.metrics.as_ref().unwrap_or(&Value::Null);
    if curve(id, false).is_some() {
        return measured(id, input);
    }
    match id {
        "html-lang-valid" => match page["lang"].as_str().filter(|l| !l.trim().is_empty()) {
            Some(lang) => binary(id, valid_language(lang), vec![text_item(lang)], None),
            None => Audit::new(id, "notApplicable"),
        },
        "is-on-https" => {
            let url = page["url"].as_str().unwrap_or("");
            let ok = page["protocol"] == "https:" || ["localhost", "127.0.0.1", "[::1]", "::1"].contains(&host(url).as_str());
            binary(id, ok, vec![Item { url: Some(url.into()), ..Item::default() }], None)
        }
        "doctype" => binary(id, page["doctype"].as_str().is_some_and(|d| d.eq_ignore_ascii_case("html")) && page["compatMode"] == "CSS1Compat", Vec::new(), None),
        "charset" => binary(id, input.response.as_ref().is_some_and(|r| r.content_type.to_lowercase().contains("charset")) || page["charsetMeta"] == true, Vec::new(), None),
        "errors-in-console" => {
            let errors = metrics["errors"].as_array().cloned().unwrap_or_default();
            let items = errors.iter().take(20).map(|e| Item { url: e[1].as_str().map(String::from), text: e[0].as_str().map(String::from), ..Item::default() }).collect();
            binary(id, errors.is_empty(), items, None)
        }
        "viewport" => match page["viewport"].as_str() {
            Some(content) => binary(id, content.to_lowercase().contains("width") || content.to_lowercase().contains("initial-scale"), Vec::new(), None),
            None => binary(id, false, Vec::new(), Some("No `<meta name=\"viewport\">` tag found".into())),
        },
        "meta-description" => {
            let text = page["description"].as_str().map(str::trim);
            binary(id, text.is_some_and(|t| !t.is_empty()), Vec::new(), (text == Some("")).then(|| "Description text is empty.".into()))
        }
        "http-status-code" => match &input.response {
            Some(r) => binary(id, r.status < 400, vec![text_item(format!("Status {}", r.status))], None),
            None => Audit::new(id, "notApplicable").explained("The status code is read from the page's load: run Navigation to check it."),
        },
        "is-crawlable" => crawlable(input),
        "robots-txt" => match &input.robots {
            None => Audit::new(id, "notApplicable").explained("robots.txt couldn't be read for this page."),
            Some((status, _)) if *status >= 500 => binary(id, false, Vec::new(), Some(format!("robots.txt answered with status {status}."))),
            Some((status, _)) if *status >= 400 => Audit::new(id, "notApplicable").explained(format!("No robots.txt (status {status}).")),
            Some((_, body)) => {
                let bad = invalid_lines(body);
                binary(id, bad.is_empty(), bad.iter().take(20).map(|(n, l)| text_item(format!("Line {n}: {l}"))).collect(), None)
            }
        },
        "hreflang" => {
            let links = page["hreflangs"].as_array().cloned().unwrap_or_default();
            let bad: Vec<_> = links.iter().filter(|l| {
                let code = l[0].as_str().unwrap_or("");
                !(code.eq_ignore_ascii_case("x-default") || valid_language(code)) || l[1].as_str().unwrap_or("").is_empty()
            }).collect();
            binary(id, bad.is_empty(), bad.iter().map(|l| text_item(l[0].as_str().unwrap_or(""))).collect(), None)
        }
        "canonical" => {
            let links = page["canonicals"].as_array().cloned().unwrap_or_default();
            if links.is_empty() {
                return Audit::new(id, "notApplicable");
            }
            let mut targets: Vec<&str> = links.iter().filter_map(|l| l[1].as_str()).collect();
            targets.sort();
            targets.dedup();
            if targets.len() > 1 {
                return binary(id, false, Vec::new(), Some(format!("Multiple conflicting URLs ({})", targets.join(", "))));
            }
            let target = targets.first().and_then(|t| glib::Uri::parse(t, glib::UriFlags::NONE).ok()).filter(|u| ["http", "https"].contains(&u.scheme().as_str()));
            let Some(target) = target else {
                return binary(id, false, Vec::new(), Some(format!("Invalid URL ({})", links[0][0].as_str().unwrap_or(""))));
            };
            let there = target.host().map(|h| h.to_lowercase()).unwrap_or_default();
            if !same_site(&there, &host(page["url"].as_str().unwrap_or(""))) {
                return binary(id, false, Vec::new(), Some(format!("Points to a different domain ({there})")));
            }
            binary(id, true, Vec::new(), None)
        }
        "dom-size" => {
            let dom = &page["dom"];
            let count = dom["elements"].as_f64().unwrap_or(0.0);
            let n = |k: &str| dom[k].as_f64().unwrap_or(0.0) as i64;
            Audit {
                score: Some(score(count, 818.0, 1_400.0)),
                value: Some(count),
                unit: Some("element"),
                display_value: Some(format!("{} elements", count as i64)),
                items: vec![text_item(format!("Total DOM elements: {}", count as i64)), text_item(format!("Maximum DOM depth: {}", n("depth"))), text_item(format!("Maximum child elements: {}", n("children")))],
                ..Audit::new(id, "numeric")
            }
        }
        "render-blocking-resources" | "uses-text-compression" | "modern-image-formats" | "uses-responsive-images" | "offscreen-images" | "total-byte-weight" => network(id, input),
        "server-response-time" => match metrics["ttfb"].as_f64() {
            Some(ttfb) => Audit { value: Some(ttfb), unit: Some("millisecond"), display_value: Some(format!("Root document took {} ms", ttfb.round() as i64)), ..binary(id, ttfb < 600.0, Vec::new(), None) },
            None => Audit::new(id, "notApplicable"),
        },
        "redirects" => {
            let count = metrics["redirects"].as_f64().unwrap_or(0.0) as i64;
            Audit { display_value: (count > 0).then(|| format!("{count} redirect{}", if count == 1 { "" } else { "s" })), ..binary(id, count < 2, Vec::new(), None) }
        }
        "lcp-lazy-loaded" => match metrics["lcpElement"].as_str() {
            Some(el) => binary(id, metrics["lcpLazy"] != true, vec![Item { node: Some([el.into(), String::new(), String::new()]), ..Item::default() }], None),
            None => Audit::new(id, "notApplicable"),
        },
        _ => found(id, page),
    }
}

/// The audits the page script checked: how many, and which failed.
fn found(id: &str, page: &Value) -> Audit {
    let finding = &page["findings"][id];
    if !finding.is_object() {
        return Audit::new(id, "error").explained("Not checked");
    }
    let failing: Vec<_> = finding["failing"].as_array().map(|f| f.iter().filter_map(node).collect()).unwrap_or_default();
    if finding["checked"].as_f64().unwrap_or(0.0) <= 0.0 && failing.is_empty() {
        return Audit::new(id, "notApplicable");
    }
    let items = failing.iter().enumerate().map(|(i, n)| Item { node: Some(n.clone()), text: finding["values"][i].as_str().map(String::from), ..Item::default() }).collect();
    binary(id, failing.is_empty(), items, None)
}

fn crawlable(input: &Input) -> Audit {
    let blocked = |v: &str| v.to_lowercase().split(',').any(|p| matches!(p.trim(), "noindex" | "none"));
    let mut items: Vec<Item> = input.page["robots"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|c| blocked(c)).map(|c| text_item(format!("<meta name=\"robots\" content=\"{c}\">"))).collect();
    if let Some(r) = input.response.as_ref().filter(|r| blocked(&r.robots_tag)) {
        items.push(text_item(format!("X-Robots-Tag: {}", r.robots_tag)));
    }
    if let Some((status, body)) = &input.robots {
        let path = glib::Uri::parse(input.page["url"].as_str().unwrap_or(""), glib::UriFlags::NONE).map(|u| u.path().to_string()).unwrap_or_default();
        if *status < 400 && blocks(body, if path.is_empty() { "/" } else { &path }) {
            items.push(text_item("robots.txt blocks this page"));
        }
    }
    binary("is-crawlable", items.is_empty(), items, None)
}

fn measured(id: &str, input: &Input) -> Audit {
    let m = input.metrics.as_ref().unwrap_or(&Value::Null);
    let fcp = m["fcp"].as_f64();
    let (value, why) = match id {
        "first-contentful-paint" => (fcp, Some("The page painted nothing that counts, or WebKit didn't report it.")),
        "largest-contentful-paint" => (m["lcp"].as_f64(), Some(if m["lcpSupported"] == true { "No largest contentful paint was reported." } else { "This WebKit doesn't report largest contentful paint." })),
        "cumulative-layout-shift" => (m["cls"].as_f64(), None),
        "total-blocking-time" => match fcp {
            None => (None, Some("Needs First Contentful Paint.")),
            Some(fcp) => {
                let end = m["load"].as_f64().map(|l| l.max(fcp) + 5_000.0).or(m["now"].as_f64()).unwrap_or(f64::INFINITY);
                let mut total = 0.0;
                for task in m["tasks"].as_array().into_iter().flatten() {
                    let (Some(start), Some(duration)) = (task[0].as_f64(), task[1].as_f64()) else { continue };
                    let (from, to) = (start.max(fcp), (start + duration).min(end));
                    if to > from {
                        // Only what's over 50 ms blocks, counted for the part after FCP.
                        total += ((to - from) - (50.0 - (from - start)).max(0.0)).max(0.0);
                    }
                }
                (Some(total), None)
            }
        },
        _ => (input.speed_index, Some("Speed Index needs pictures of the page as it loads: the tab must be on screen.")),
    };
    let Some(value) = value.filter(|v| v.is_finite()) else {
        let a = Audit::new(id, "error");
        return match why {
            Some(why) => a.explained(why),
            None => a,
        };
    };
    let (p10, median) = curve(id, input.mobile).unwrap_or((1.0, 2.0));
    let shown = match id {
        "cumulative-layout-shift" => format!("{value:.3}"),
        "total-blocking-time" => format!("{} ms", value.round() as i64),
        _ => format!("{:.1} s", value / 1000.0),
    };
    Audit { score: Some(score(value, p10, median)), value: Some(value), unit: Some(if id == "cumulative-layout-shift" { "unitless" } else { "millisecond" }), display_value: Some(shown), ..Audit::new(id, "numeric") }
}

/// A resource timing entry; sizes are given only for the page's own origin, or another that says
/// Timing-Allow-Origin.
struct Resource {
    url: String,
    kind: String,
    start: f64,
    end: f64,
    encoded: f64,
    decoded: f64,
    bytes: f64,
}

impl Resource {
    fn of(raw: &Value) -> Option<Resource> {
        let n = |k: &str| raw[k].as_f64().unwrap_or(0.0);
        Some(Resource { url: raw["name"].as_str()?.into(), kind: raw["type"].as_str().unwrap_or("").into(), start: n("start"), end: n("end"), encoded: n("encoded"), decoded: n("decoded"), bytes: n("transfer").max(n("encoded")) })
    }
}

fn network(id: &str, input: &Input) -> Audit {
    let page = &input.page;
    let resources: Vec<Resource> = page["resources"].as_array().into_iter().flatten().filter_map(Resource::of).collect();
    let mut by_url: HashMap<&str, &Resource> = HashMap::new();
    for r in &resources {
        by_url.entry(r.url.as_str()).or_insert(r);
    }
    let throughput = if input.mobile { 1_638.4 } else { 10_240.0 };
    let opportunity = |items: Vec<Item>, bytes: f64, ms: Option<f64>| {
        let ms = ms.unwrap_or(bytes * 8.0 / throughput);
        let shown = (!items.is_empty()).then(|| if bytes > 0.0 { format!("Est. savings of {} KiB", (bytes / 1024.0).round() as i64) } else { format!("Est. savings of {} ms", ms as i64) });
        Audit { score: Some(if items.is_empty() { 1.0 } else { wasted(ms) }), items, display_value: shown, savings_ms: Some(ms), savings_bytes: Some(bytes), ..Audit::new(id, "numeric") }
    };
    let document = &page["document"];
    match id {
        "render-blocking-resources" => {
            let fcp = input.metrics.as_ref().and_then(|m| m["fcp"].as_f64());
            let mut items = Vec::new();
            let mut longest: f64 = 0.0;
            for e in page["head"].as_array().into_iter().flatten() {
                let Some(r) = e["url"].as_str().and_then(|u| by_url.get(u)) else { continue };
                if fcp.is_some_and(|f| r.start > f) {
                    continue;
                }
                let duration = (r.end - r.start).max(0.0);
                longest = longest.max(duration);
                items.push(Item { url: Some(r.url.clone()), bytes: Some(r.bytes), ms: Some(duration), ..Item::default() });
            }
            let ms = if items.is_empty() { 0.0 } else { longest };
            opportunity(items, 0.0, Some(ms))
        }
        "uses-text-compression" => {
            let mut candidates: Vec<&Resource> = resources.iter().filter(|r| ["script", "css", "link", "xmlhttprequest", "fetch", "navigation"].contains(&r.kind.as_str())).collect();
            let made = document.is_object().then(|| Resource::of(&json!({"name": page["url"], "type": "navigation", "transfer": document["transfer"], "encoded": document["encoded"], "decoded": document["decoded"]}))).flatten();
            candidates.extend(made.as_ref());
            let (mut items, mut saved) = (Vec::new(), 0.0);
            for r in candidates.into_iter().filter(|r| r.decoded >= 1_400.0 && r.encoded > 0.0 && r.encoded >= r.decoded * 0.95) {
                // A typical gzip of text saves about two thirds.
                let wasted = r.encoded * 0.65;
                if wasted >= 1_400.0 {
                    saved += wasted;
                    items.push(Item { url: Some(r.url.clone()), bytes: Some(wasted), ..Item::default() });
                }
            }
            opportunity(items, saved, None)
        }
        "modern-image-formats" | "uses-responsive-images" | "offscreen-images" => {
            let viewport = page["height"].as_f64().unwrap_or(800.0);
            let ratio = page["dpr"].as_f64().unwrap_or(1.0);
            let (mut items, mut saved, mut seen) = (Vec::new(), 0.0, Vec::new());
            for image in page["images"].as_array().into_iter().flatten() {
                let Some(src) = image["src"].as_str().filter(|s| !s.starts_with("data:") && !seen.contains(s)) else { continue };
                seen.push(src);
                let Some(r) = by_url.get(src).filter(|r| r.bytes > 0.0) else { continue };
                let n = |k: &str| image[k].as_f64().unwrap_or(0.0);
                let wasted = match id {
                    "modern-image-formats" => {
                        let path = glib::Uri::parse(src, glib::UriFlags::NONE).map(|u| u.path().to_lowercase()).unwrap_or_else(|_| src.to_lowercase());
                        let share = if path.ends_with(".jpg") || path.ends_with(".jpeg") { 0.3 } else if [".png", ".gif", ".bmp"].iter().any(|s| path.ends_with(s)) { 0.5 } else { 0.0 };
                        r.bytes * share
                    }
                    "uses-responsive-images" => {
                        let (natural, shown) = (n("nw") * n("nh"), n("dw") * n("dh") * ratio * ratio);
                        if natural > 0.0 && shown > 0.0 && natural > shown { r.bytes * (1.0 - shown / natural) } else { 0.0 }
                    }
                    _ if n("top") > viewport * 3.0 && image["lazy"] != true => r.bytes,
                    _ => 0.0,
                };
                if wasted >= 4_096.0 {
                    saved += wasted;
                    items.push(Item { node: node(&image["n"]), url: Some(src.into()), bytes: Some(wasted), ..Item::default() });
                }
            }
            opportunity(items, saved, None)
        }
        _ => {
            // total-byte-weight: what the page asked for, where sizes are known.
            let total = resources.iter().map(|r| r.bytes).sum::<f64>() + document["transfer"].as_f64().unwrap_or(0.0).max(document["encoded"].as_f64().unwrap_or(0.0));
            let mut largest: Vec<&Resource> = resources.iter().collect();
            largest.sort_by(|a, b| b.bytes.total_cmp(&a.bytes));
            Audit {
                score: Some(score(total, 2_667.0 * 1024.0, 4_000.0 * 1024.0)),
                value: Some(total),
                unit: Some("byte"),
                display_value: Some(format!("Total size was {} KiB", (total / 1024.0).round() as i64)),
                items: largest.iter().take(10).map(|r| Item { url: Some(r.url.clone()), bytes: Some(r.bytes), ..Item::default() }).collect(),
                ..Audit::new(id, "numeric")
            }
        }
    }
}

/// robots.txt's lines that aren't a known directive, by line number.
fn invalid_lines(body: &str) -> Vec<(usize, String)> {
    const KNOWN: [&str; 10] = ["user-agent", "disallow", "allow", "sitemap", "crawl-delay", "clean-param", "host", "request-rate", "visit-time", "noindex"];
    body.lines().enumerate().filter_map(|(n, raw)| {
        let line = raw.split('#').next().unwrap_or("").trim();
        let known = line.split_once(':').is_some_and(|(name, _)| KNOWN.contains(&name.trim().to_lowercase().as_str()));
        (!line.is_empty() && !known).then(|| (n + 1, line.chars().take(120).collect()))
    }).collect()
}

/// Whether robots.txt's rules for every crawler block this path.
fn blocks(body: &str, path: &str) -> bool {
    let (mut applies, mut group) = (false, false);
    let (mut disallowed, mut allowed) = (Vec::new(), Vec::new());
    for raw in body.lines() {
        let Some((name, value)) = raw.split('#').next().unwrap_or("").trim().split_once(':') else { continue };
        let value = value.trim().to_string();
        match name.trim().to_lowercase().as_str() {
            "user-agent" => {
                if !group {
                    applies = false;
                }
                group = true;
                applies |= value == "*";
            }
            "disallow" | "allow" => {
                group = false;
                if applies && !value.is_empty() {
                    if name.trim().eq_ignore_ascii_case("allow") { allowed.push(value) } else { disallowed.push(value) }
                }
            }
            _ => {}
        }
    }
    let longest = |rules: &[String]| rules.iter().filter(|r| path.starts_with(&r.replace('*', ""))).map(|r| r.len() as i64).max().unwrap_or(-1);
    longest(&disallowed) > longest(&allowed)
}

// Speed Index: histogram and progress adapted from Speedline (MIT, Copyright (c) Pierre-Marie
// Dartus): each frame's colour histogram (near-white pixels left out) against the first and the
// last frame gives its visual progress, and Speed Index is the area above the progress curve.
// WebKit records no filmstrip, so the frames are snapshots of the view taken while the page loads.

const BINS: usize = 256;

/// Per-channel histograms (R, G, B: 768 counts) of a B8G8R8A8 premultiplied image, every `step`th
/// pixel each way, over white, without pixels whose channels are all 249 or more, as speedline's
/// isWhitePixel leaves them out.
pub fn histogram(bgra: &[u8], width: usize, height: usize, step: usize) -> Vec<u32> {
    let mut counts = vec![0u32; BINS * 3];
    for y in (0..height).step_by(step.max(1)) {
        for x in (0..width).step_by(step.max(1)) {
            let Some(p) = bgra.get((y * width + x) * 4..(y * width + x) * 4 + 4) else { continue };
            let under = 255 - p[3] as usize;
            let (r, g, b) = ((p[2] as usize + under).min(255), (p[1] as usize + under).min(255), (p[0] as usize + under).min(255));
            if r >= 249 && g >= 249 && b >= 249 {
                continue;
            }
            counts[r] += 1;
            counts[BINS + g] += 1;
            counts[BINS * 2 + b] += 1;
        }
    }
    counts
}

/// speedline's calculateFrameProgress, 0 to 1, in whole percent as speedline floors it.
fn progress(current: &[u32], initial: &[u32], target: &[u32]) -> f64 {
    let (mut total, mut matched) = (0i64, 0i64);
    for ((c, i), t) in current.iter().zip(initial).zip(target) {
        let (c, i, t) = (*c as i64, *i as i64, *t as i64);
        matched += (c - i).abs().min((t - i).abs());
        total += (t - i).abs();
    }
    if total == 0 { 1.0 } else { (matched as f64 * 100.0 / total as f64).floor() / 100.0 }
}

/// Speed Index in ms from frames timed from navigation start, each showing the screen from its
/// time until the next frame's (or `end`, when the filmstrip stopped). Before First Contentful
/// Paint the screen counts as blank; a frame still on screen at FCP counts from then. None when
/// the filmstrip stopped before FCP.
pub fn speed_index(frames: &[(f64, Vec<u32>)], fcp: Option<f64>, end: Option<f64>) -> Option<f64> {
    let (fcp, last) = (fcp?, frames.last()?);
    if end.unwrap_or(last.0) < fcp {
        return None;
    }
    let blank = vec![0u32; BINS * 3];
    let mut points = vec![(0.0, 0.0)];
    for (i, frame) in frames.iter().enumerate() {
        let until = frames.get(i + 1).map_or(end.unwrap_or(frame.0).max(frame.0), |f| f.0);
        let from = frame.0.max(fcp);
        if from <= until && (from > 0.0 || until > 0.0) {
            points.push((from, progress(&frame.1, &blank, &last.1)));
        }
    }
    let area: f64 = points.windows(2).map(|w| (1.0 - w[0].1) * (w[1].0 - w[0].0)).sum();
    Some(area.max(fcp))
}

/// The report as Lighthouse's result JSON (LHR), for tools that read it.
pub fn lhr(report: &Report) -> Value {
    let audits: Map<String, Value> = report.audits.iter().map(|(id, a)| (id.clone(), audit_json(a))).collect();
    let categories: Map<String, Value> = report.categories.iter().map(|c| {
        let refs: Vec<Value> = refs(c).iter().filter(|r| report.audits.contains_key(r.0)).map(|r| json!({"id": r.0, "weight": r.1, "group": r.2})).collect();
        (c.to_string(), json!({"id": c, "title": category_title(c), "score": report.score(c), "auditRefs": refs}))
    }).collect();
    let (w, h) = report.viewport;
    let fetched = report.fetched.to_utc().ok().and_then(|d| d.format("%Y-%m-%dT%H:%M:%S.%fZ").ok()).map(|s| s.to_string()).unwrap_or_default();
    let mut warnings = vec![NOTE.to_string()];
    warnings.extend(report.warnings.iter().cloned());
    json!({
        "lighthouseVersion": VERSION,
        "requestedUrl": report.url, "mainDocumentUrl": report.url, "finalDisplayedUrl": report.url, "finalUrl": report.url,
        "fetchTime": fetched,
        "gatherMode": if report.navigation { "navigation" } else { "snapshot" },
        "userAgent": report.user_agent,
        "environment": {"networkUserAgent": report.user_agent, "hostUserAgent": report.user_agent, "benchmarkIndex": 0, "viewport": {"width": w, "height": h, "devicePixelRatio": report.dpr}},
        "runWarnings": warnings,
        "configSettings": {"formFactor": if report.mobile { "mobile" } else { "desktop" }, "locale": "en-US", "throttlingMethod": "provided", "onlyCategories": report.categories,
            "screenEmulation": {"mobile": report.mobile, "width": w, "height": h, "deviceScaleFactor": report.dpr, "disabled": false}},
        "audits": audits,
        "categories": categories,
        "categoryGroups": GROUPS.iter().map(|(id, title)| (id.to_string(), json!({"title": title}))).collect::<Map<_, _>>(),
        "timing": {"total": report.duration},
        "i18n": {"rendererFormattedStrings": {}},
    })
}

fn audit_json(a: &Audit) -> Value {
    let mut out = json!({"id": a.id, "title": a.title(), "description": entry(&a.id).map_or("", |e| e.3), "score": a.score, "scoreDisplayMode": a.display});
    let o = out.as_object_mut().unwrap();
    for (key, value) in [("numericValue", a.value.map(Value::from)), ("numericUnit", a.unit.map(Value::from)), ("displayValue", a.display_value.clone().map(Value::from)), ("explanation", a.explanation.clone().map(Value::from))] {
        if let Some(value) = value {
            o.insert(key.into(), value);
        }
    }
    if let Some(first) = a.items.first() {
        let mut headings = Vec::new();
        for (on, key, kind, label) in [(first.node.is_some(), "node", "node", "Element"), (first.url.is_some(), "url", "url", "URL"), (first.text.is_some(), "text", "text", ""), (first.bytes.is_some(), "wastedBytes", "bytes", "Size"), (first.ms.is_some(), "wastedMs", "ms", "Time")] {
            if on {
                headings.push(json!({"key": key, "valueType": kind, "label": label}));
            }
        }
        let items: Vec<Value> = a.items.iter().map(|i| {
            let mut row = Map::new();
            if let Some([snippet, selector, label]) = &i.node {
                row.insert("node".into(), json!({"type": "node", "snippet": snippet, "selector": selector, "nodeLabel": label}));
            }
            for (key, value) in [("url", i.url.clone().map(Value::from)), ("text", i.text.clone().map(Value::from)), ("wastedBytes", i.bytes.map(Value::from)), ("wastedMs", i.ms.map(Value::from))] {
                if let Some(value) = value {
                    row.insert(key.into(), value);
                }
            }
            Value::Object(row)
        }).collect();
        let mut details = json!({"type": if a.savings_bytes.is_some() { "opportunity" } else { "table" }, "headings": headings, "items": items});
        if let Some(bytes) = a.savings_bytes {
            details["overallSavingsBytes"] = bytes.into();
            details["overallSavingsMs"] = a.savings_ms.unwrap_or(0.0).into();
        }
        o.insert("details".into(), details);
    }
    out
}

// The window.

pub struct Lighthouse {
    window: adw::Window,
    navigation: gtk::ToggleButton,
    mobile: gtk::ToggleButton,
    checks: [gtk::CheckButton; 4],
    analyze: gtk::Button,
    save: gtk::Button,
    spinner: gtk::Spinner,
    stage: gtk::Label,
    body: gtk::Box,
    report: RefCell<Option<Report>>,
    /// Which run is going; Cancel starts another that none is.
    run: Cell<u32>,
    running: Cell<bool>,
}

impl Lighthouse {
    fn busy(&self, stage: Option<&str>) {
        let running = self.running.get();
        self.analyze.set_label(if running { "Cancel" } else if self.navigation.is_active() { "Analyze page load" } else { "Analyze page" });
        self.spinner.set_spinning(running);
        self.stage.set_label(stage.unwrap_or(""));
        self.save.set_sensitive(!running && self.report.borrow().is_some());
        for w in [self.navigation.parent(), self.mobile.parent()].into_iter().flatten() {
            w.set_sensitive(!running);
        }
    }
}

/// Lighthouse's colours for a score: pass, average, fail.
fn colour(score: f64) -> &'static str {
    let shown = (score * 100.0).round();
    if shown >= 90.0 { "#0c6" } else if shown >= 50.0 { "#fa3" } else { "#f33" }
}

/// Lighthouse's titles mark code with backticks.
fn markup(title: &str) -> String {
    title.split('`').enumerate().map(|(i, part)| {
        let part = glib::markup_escape_text(part);
        if i % 2 == 1 { format!("<tt>{part}</tt>") } else { part.to_string() }
    }).collect()
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).selectable(true).css_classes(classes.to_vec()).build()
}

fn gauge(title: &str, score: Option<f64>, (passed, total): (usize, usize)) -> gtk::Box {
    let ring = gtk::DrawingArea::builder().content_width(56).content_height(56).build();
    ring.set_draw_func(move |area, cr, w, h| {
        let (x, y, r) = (w as f64 / 2.0, h as f64 / 2.0, (w.min(h) as f64 / 2.0) - 3.0);
        cr.set_line_width(4.0);
        let ink = area.color();
        cr.set_source_rgba(ink.red() as f64, ink.green() as f64, ink.blue() as f64, 0.15);
        cr.arc(x, y, r, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
        if let Some(score) = score {
            let c = gdk::RGBA::parse(colour(score)).unwrap_or(gdk::RGBA::BLACK);
            cr.set_source_rgb(c.red() as f64, c.green() as f64, c.blue() as f64);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.arc(x, y, r, -std::f64::consts::FRAC_PI_2, -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * score);
            let _ = cr.stroke();
        }
    });
    let number = gtk::Label::new(None);
    match score {
        Some(s) => number.set_markup(&format!("<span weight=\"bold\" foreground=\"{}\">{}</span>", colour(s), (s * 100.0).round() as i64)),
        None => number.set_label(&format!("{passed}/{total}")),
    }
    number.add_css_class("numeric");
    let overlay = gtk::Overlay::builder().child(&ring).halign(gtk::Align::Center).build();
    overlay.add_overlay(&number);
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    column.append(&overlay);
    column.append(&gtk::Label::builder().label(title).css_classes(["caption", "dim-label"]).build());
    column
}

fn audit_row(a: &Audit) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder().title(markup(a.title())).subtitle(glib::markup_escape_text(a.display_value.as_deref().unwrap_or("")).as_str()).build();
    let dot = gtk::Label::new(None);
    dot.set_markup(&format!("<span foreground=\"{}\">●</span>", a.score.map_or("#999", colour)));
    row.add_prefix(&dot);
    let details = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(12).margin_end(12).margin_top(8).margin_bottom(8).build();
    details.append(&label(entry(&a.id).map_or("", |e| e.3), &["dim-label"]));
    if let Some(why) = &a.explanation {
        details.append(&label(why, &["dim-label"]));
    }
    for item in a.items.iter().take(20) {
        if let Some([snippet, selector, name]) = &item.node {
            details.append(&label(if name.is_empty() { selector } else { name }, &[]));
            details.append(&label(snippet, &["monospace", "dim-label", "caption"]));
        }
        if let Some(url) = &item.url {
            details.append(&label(url, &["caption"]));
        }
        if let Some(text) = &item.text {
            details.append(&label(text, &["caption", "dim-label"]));
        }
    }
    row.add_row(&details);
    row
}

impl Browser {
    /// View › Lighthouse: its window, beside this one.
    pub fn lighthouse(self: &Rc<Self>) -> Rc<Lighthouse> {
        if let Some(l) = self.lighthouse.borrow().clone() {
            return l;
        }
        let navigation = gtk::ToggleButton::builder().label("Navigation").active(true).build();
        let snapshot = gtk::ToggleButton::builder().label("Snapshot").group(&navigation).build();
        let mobile = gtk::ToggleButton::builder().label("Mobile").build();
        let desktop = gtk::ToggleButton::builder().label("Desktop").group(&mobile).active(true).build();
        let modes = gtk::Box::builder().spacing(12).build();
        for pair in [[&navigation, &snapshot], [&mobile, &desktop]] {
            let linked = gtk::Box::builder().css_classes(["linked"]).build();
            linked.append(pair[0]);
            linked.append(pair[1]);
            modes.append(&linked);
        }
        let checks = CATEGORIES.map(|c| gtk::CheckButton::builder().label(c.1).active(true).build());
        let grid = gtk::Grid::builder().column_homogeneous(true).column_spacing(12).build();
        for (i, c) in checks.iter().enumerate() {
            grid.attach(c, (i % 2) as i32, (i / 2) as i32, 1, 1);
        }
        let analyze = gtk::Button::builder().label("Analyze page load").css_classes(["suggested-action"]).build();
        let spinner = gtk::Spinner::new();
        let stage = gtk::Label::builder().css_classes(["dim-label"]).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let save = gtk::Button::builder().label("Save…").tooltip_text("Save the report as Lighthouse JSON").sensitive(false).hexpand(true).halign(gtk::Align::End).build();
        let actions = gtk::Box::builder().spacing(8).build();
        for w in [analyze.upcast_ref::<gtk::Widget>(), spinner.upcast_ref(), stage.upcast_ref(), save.upcast_ref()] {
            actions.append(w);
        }
        let controls = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).build();
        controls.append(&modes);
        controls.append(&grid);
        controls.append(&actions);
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(14).margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).build();
        body.append(&label("Audits the page in the tab in front for performance, accessibility, best practices and SEO, the way Lighthouse does, with Search's own checks on WebKit.", &["dim-label"]));
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        content.append(&controls);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&body).build());
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&adw::HeaderBar::new());
        bars.set_content(Some(&content));
        let window = adw::Window::builder().title("Lighthouse").default_width(480).default_height(720).transient_for(&self.window).hide_on_close(true).content(&bars).build();
        // Search's own window, with Search's menus, not an application of its own.
        window.set_application(self.window.application().as_ref());
        let l = Rc::new(Lighthouse { window, navigation: navigation.clone(), mobile, checks, analyze: analyze.clone(), save: save.clone(), spinner, stage, body, report: RefCell::default(), run: Cell::new(0), running: Cell::new(false) });
        let b = self.clone();
        analyze.connect_clicked(move |_| b.lighthouse_run());
        let b = self.clone();
        save.connect_clicked(move |_| b.lighthouse_save());
        let w = Rc::downgrade(&l);
        navigation.connect_toggled(move |_| {
            if let Some(l) = w.upgrade() {
                l.busy(None);
            }
        });
        let w = Rc::downgrade(&l);
        l.window.connect_close_request(move |_| {
            if let Some(l) = w.upgrade() {
                l.run.set(l.run.get() + 1);
            }
            glib::Propagation::Proceed
        });
        *self.lighthouse.borrow_mut() = Some(l.clone());
        l
    }

    pub fn lighthouse_show(self: &Rc<Self>) {
        let l = self.lighthouse();
        // Nekoland raises a window already up only with a recent click of its own, which the
        // desktop's menu bar never gives; one shown anew comes up in front.
        l.window.set_visible(false);
        l.window.present();
    }

    /// Analyze, or Cancel the run going.
    pub fn lighthouse_run(self: &Rc<Self>) {
        let l = self.lighthouse();
        if l.running.get() {
            l.run.set(l.run.get() + 1);
            return l.busy(Some("Cancelling"));
        }
        let categories: Vec<&'static str> = CATEGORIES.iter().zip(&l.checks).filter(|(_, c)| c.is_active()).map(|(c, _)| c.0).collect();
        let (Some(page), Some(view)) = (self.current(), self.current_view()) else { return };
        let Some(url) = view.uri().map(String::from) else { return };
        if categories.is_empty() {
            return;
        }
        let (navigation, mobile) = (l.navigation.is_active(), l.mobile.is_active());
        l.run.set(l.run.get() + 1);
        let run = l.run.get();
        l.running.set(true);
        l.busy(Some(if navigation { "Loading the page" } else { "Auditing" }));
        let b = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let still = || l.run.get() == run;
            let started = Instant::now();
            let (mut metrics, mut speed, mut lent) = (None, None, false);
            if navigation {
                lent = mobile && b.device_lend();
                view.load_uri("about:blank");
                settle(&view, 5, 200, &still).await;
                // Lighthouse's storage reset, its part that loses nothing of yours: the site's cached
                // files, on disk and in memory, so each is fetched and counted again.
                if let Some(site) = crate::site_data::site(&url).filter(|_| still()) {
                    let cleared = Rc::new(Cell::new(false));
                    let c = cleared.clone();
                    crate::site_data::remove(&view, &site, webkit::WebsiteDataTypes::DISK_CACHE | webkit::WebsiteDataTypes::MEMORY_CACHE, move || c.set(true));
                    for _ in 0..250 {
                        if cleared.get() {
                            break;
                        }
                        glib::timeout_future(std::time::Duration::from_millis(20)).await;
                    }
                }
                let content = view.user_content_manager();
                let script = webkit::UserScript::for_world(include_str!("lighthouse-observer.js"), webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, WORLD, &[], &[]);
                if let Some(content) = &content {
                    content.add_script(&script);
                }
                let filming = Rc::new(Cell::new(still()));
                let film = glib::MainContext::default().spawn_local(film(view.clone(), filming.clone()));
                if still() {
                    view.load_uri(&url);
                    settle(&view, 45, 1_500, &still).await;
                }
                if still() {
                    l.busy(Some("Measuring"));
                    metrics = call(&view, include_str!("lighthouse-metrics.js")).await;
                }
                filming.set(false);
                let (frames, end) = film.await.unwrap_or_default();
                if let Some(origin) = metrics.as_ref().and_then(|m| m["timeOrigin"].as_f64()) {
                    let frames: Vec<_> = frames.into_iter().map(|(ms, h)| (ms - origin, h)).collect();
                    speed = speed_index(&frames, metrics.as_ref().and_then(|m| m["fcp"].as_f64()), end.map(|e| e - origin));
                }
                if let Some(content) = &content {
                    content.remove_script(&script);
                }
            }
            let mut found = None;
            if still() {
                l.busy(Some("Auditing"));
                found = call(&view, include_str!("lighthouse-collect.js")).await;
            }
            let mut robots_txt = None;
            if let Some(here) = found.as_ref().and_then(|p| p["url"].as_str()).filter(|_| still() && categories.contains(&SEO)) {
                l.busy(Some("Reading robots.txt"));
                robots_txt = robots(here).await;
            }
            if lent {
                b.device_off(&page);
            }
            let response = view.main_resource().and_then(|r| r.response()).map(|r| {
                let header = |name: &str| r.http_headers().and_then(|h| h.one(name)).map(String::from).unwrap_or_default();
                Response { status: r.status_code(), content_type: header("Content-Type"), robots_tag: header("X-Robots-Tag") }
            }).filter(|r| r.status > 0);
            if !still() {
                // Cancelled before the page came back: it comes back.
                if view.uri().as_deref() == Some("about:blank") {
                    view.load_uri(&url);
                }
                l.running.set(false);
                return l.busy(None);
            }
            l.running.set(false);
            let Some(page) = found else {
                return l.busy(Some("The page couldn't be audited"));
            };
            let input = Input { navigation, mobile, page, metrics, speed_index: speed, response, robots: robots_txt };
            let mut report = report(&input, &categories, glib::DateTime::now_local().unwrap_or_else(|_| glib::DateTime::now_utc().unwrap()));
            report.duration = started.elapsed().as_secs_f64() * 1000.0;
            b.lighthouse_report(&l, report);
            l.busy(None);
        });
    }

    fn lighthouse_report(&self, l: &Lighthouse, r: Report) {
        while let Some(child) = l.body.first_child() {
            l.body.remove(&child);
        }
        let gauges = gtk::Box::builder().homogeneous(true).spacing(8).build();
        for c in &r.categories {
            gauges.append(&gauge(category_title(c), r.score(c), r.fraction(c)));
        }
        l.body.append(&gauges);
        let time = r.fetched.format("%H:%M").map(|t| t.to_string()).unwrap_or_default();
        l.body.append(&label(&format!("{}\n{} · {} · {} × {} · {time}", r.url, if r.navigation { "Navigation" } else { "Snapshot" }, if r.mobile { "Mobile" } else { "Desktop" }, r.viewport.0 as i64, r.viewport.1 as i64), &["caption", "dim-label"]));
        for warning in &r.warnings {
            l.body.append(&label(warning, &["caption", "warning"]));
        }
        for c in &r.categories {
            let audits = r.audits_in(c);
            l.body.append(&gtk::Label::builder().label(category_title(c)).xalign(0.0).css_classes(["heading"]).build());
            let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
            for a in audits.iter().filter(|a| (a.scored() && !a.passed()) || (a.display == "numeric" && a.value.is_some() && a.metric())) {
                list.append(&audit_row(a));
            }
            for a in audits.iter().filter(|a| a.display == "error") {
                list.append(&audit_row(a));
            }
            let passed: Vec<_> = audits.iter().filter(|a| a.scored() && a.passed() && !a.metric()).collect();
            if !passed.is_empty() {
                let more = adw::ExpanderRow::builder().title(format!("Passed audits ({})", passed.len())).build();
                for a in passed {
                    more.add_row(&audit_row(a));
                }
                list.append(&more);
            }
            l.body.append(&list);
        }
        if let Some(scroll) = l.body.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() {
            scroll.vadjustment().set_value(0.0);
        }
        *l.report.borrow_mut() = Some(r);
    }

    pub fn lighthouse_save(self: &Rc<Self>) {
        let l = self.lighthouse();
        let Some((text, name)) = l.report.borrow().as_ref().map(|r| {
            let site = host(&r.url);
            let day = r.fetched.format("%Y-%m-%d").map(|d| d.to_string()).unwrap_or_default();
            (serde_json::to_string_pretty(&lhr(r)).unwrap_or_default(), format!("{}-{day}.json", if site.is_empty() { "page" } else { &site }))
        }) else { return };
        let dialog = gtk::FileDialog::builder().title("Save Lighthouse Report").initial_folder(&crate::recorder::downloads()).initial_name(name).build();
        let l2 = l.clone();
        dialog.save(Some(&l.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            if let Err(e) = file.replace_contents(text.as_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION, NO_CANCEL) {
                l2.stage.set_label(&format!("Couldn't save: {}", e.message()));
            }
        });
    }
}

/// A function body run in Lighthouse's world, its answer as JSON.
async fn call(view: &webkit::WebView, body: &str) -> Option<Value> {
    let answer = view.call_async_javascript_function_future(body, None, Some(WORLD), None).await.ok()?;
    serde_json::from_str(&answer.to_json(0)?).ok()
}

/// Until the view has loaded what it was loading and gone quiet: up to `timeout` seconds, then
/// `quiet` milliseconds more.
async fn settle(view: &webkit::WebView, timeout: u64, quiet: u64, still: &impl Fn() -> bool) {
    let start = Instant::now();
    let mut seen = view.is_loading();
    while start.elapsed() < Duration::from_secs(timeout) && still() {
        glib::timeout_future(Duration::from_millis(50)).await;
        if view.is_loading() {
            seen = true;
        } else if seen || start.elapsed() > Duration::from_secs(1) {
            break;
        }
    }
    glib::timeout_future(Duration::from_millis(quiet)).await;
}

/// Snapshots of the view about every 16 ms while `on`, keeping frames that changed, each at the
/// time it arrived (ms since the epoch, as performance.timeOrigin), so an in-flight snapshot never
/// appears earlier; and when the last arrived.
async fn film(view: webkit::WebView, on: Rc<Cell<bool>>) -> (Vec<(f64, Vec<u32>)>, Option<f64>) {
    let (mut frames, mut end, mut captured) = (Vec::<(f64, Vec<u32>)>::new(), None, 0);
    for _ in 0..3_000 {
        if !on.get() {
            break;
        }
        if let Ok(texture) = view.snapshot_future(webkit::SnapshotRegion::Visible, webkit::SnapshotOptions::NONE).await {
            if !on.get() {
                break;
            }
            let time = glib::real_time() as f64 / 1000.0;
            let (w, h) = (texture.width() as usize, texture.height() as usize);
            let mut data = vec![0u8; w * h * 4];
            texture.download(&mut data, w * 4);
            // About 160 pixels across, as the Mac's snapshots are.
            let counts = histogram(&data, w, h, w / 160);
            if frames.last().is_none_or(|f| f.1 != counts) {
                frames.push((time, counts));
            }
            captured += 1;
            end = Some(time);
        }
        glib::timeout_future(Duration::from_millis(16)).await;
    }
    if captured < 2 { (Vec::new(), None) } else { (frames, end) }
}

/// The site's robots.txt, its status and up to its first 500 kB: a server that never stops can't
/// fill memory.
async fn robots(page: &str) -> Option<(u32, String)> {
    let uri = glib::Uri::parse(page, glib::UriFlags::NONE).ok().filter(|u| ["http", "https"].contains(&u.scheme().as_str()))?;
    let url = glib::Uri::build(glib::UriFlags::NONE, &uri.scheme(), None, uri.host().as_deref(), uri.port(), "/robots.txt", None, None).to_str();
    let session = crate::proxy::session();
    session.set_timeout(10);
    let message = soup::Message::new("GET", &url).ok()?;
    let stream = session.send_future(&message, glib::Priority::LOW).await.ok()?;
    let (data, read, _) = stream.read_all_future(vec![0u8; 500_000], glib::Priority::LOW).await.ok()?;
    Some((message.status().into_glib() as u32, String::from_utf8_lossy(&data[..read]).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_and_report() {
        // Lighthouse's curve: 0.9 at p10 (floored, so 0.89 or 0.9), 0.5 at the median.
        let (p10, median) = curve("first-contentful-paint", false).unwrap();
        assert!((0.89..=0.9).contains(&score(p10, p10, median)));
        assert_eq!(score(median, p10, median), 0.5);
        assert_eq!((score(0.0, p10, median), score(1e9, p10, median)), (1.0, 0.0));
        assert!(score(1_200.0, p10, median) < score(1_000.0, p10, median));
        assert!((erf(1.0) - 0.8427).abs() < 1e-4 && erf(0.0) == 0.0);
        assert_eq!(weighted(&[(Some(1.0), 10.0), (Some(0.0), 30.0), (None, 25.0), (Some(0.0), 0.0)]), Some(0.25));
        assert_eq!(weighted(&[(None, 10.0)]), None);

        let page = json!({"url": "http://127.0.0.1:8771/t.html", "lang": "en", "doctype": "html", "compatMode": "CSS1Compat", "width": 1280, "height": 720, "dpr": 1, "protocol": "http:", "viewport": null, "description": null,
            "findings": {"image-alt": {"checked": 2, "failing": [["<img src=\"a.png\">", "img", "img"]], "values": []}, "button-name": {"checked": 1, "failing": [], "values": []}}});
        let input = Input { navigation: true, mobile: false, page, metrics: Some(json!({"fcp": 400.0, "cls": 0.0, "tasks": [[500.0, 130.0]], "errors": []})), speed_index: Some(900.0), response: Some(Response { status: 200, content_type: "text/html".into(), robots_tag: String::new() }), robots: Some((200, "User-agent: *\nDisallow: /t.html\nnonsense".into())) };
        let r = report(&input, &[PERF, A11Y, SEO], glib::DateTime::now_utc().unwrap());
        assert_eq!(r.audits["total-blocking-time"].value, Some(80.0));
        assert_eq!(r.audits["image-alt"].score, Some(0.0));
        assert_eq!(r.audits["image-alt"].items.len(), 1);
        assert_eq!(r.audits["largest-contentful-paint"].display, "error");
        assert_eq!(r.audits["is-crawlable"].score, Some(0.0));
        assert_eq!(r.audits["robots-txt"].items, vec![text_item("Line 3: nonsense")]);
        // Accessibility: image-alt (10) fails, button-name (10) passes, html-has-lang isn't found.
        let a11y = r.score(A11Y).unwrap();
        assert!(a11y > 0.0 && a11y < 1.0);
        let out = lhr(&r);
        for key in ["lighthouseVersion", "requestedUrl", "finalUrl", "finalDisplayedUrl", "fetchTime", "audits", "categories", "configSettings"] {
            assert!(out.get(key).is_some(), "{key}");
        }
        assert_eq!(out["categories"]["accessibility"]["score"], json!(a11y));
        assert_eq!(out["audits"]["image-alt"]["details"]["items"][0]["node"]["snippet"], "<img src=\"a.png\">");
        assert!(out["categories"].get("best-practices").is_none());

        // A frame half way at FCP, done 500 ms later: the area over the curve.
        let target = histogram(&[0, 0, 0, 255, 0, 0, 0, 255], 2, 1, 1);
        let half = histogram(&[0, 0, 0, 255, 255, 255, 255, 255], 2, 1, 1);
        assert_eq!(progress(&half, &vec![0; 768], &target), 0.5);
        assert_eq!(speed_index(&[(400.0, half), (900.0, target)], Some(400.0), Some(1000.0)), Some(650.0));
    }
}
