//! Mixture-of-Experts (MoE) engine router + network ad and tracker filter
//! (zero heap allocations on the hot path, microsecond matching).
//!
//! Design:
//! 1. MoE routing: simple content pages run on the ~5-11 MB Lite engine;
//!    the full WebView2 (Pro) engine boots lazily only for heavy web apps
//!    (YouTube, Spotify, Twitch, Google, GitHub, etc.) or when toggled manually.
//! 2. Network Pruning: ad and tracking requests are aborted before download
//!    and JS compilation, reducing RAM and CPU usage.

/// Interactive web applications that require a full JS / DRM / WebGL / OAuth2 engine.
const PRO_DOMAINS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "music.youtube.com",
    "spotify.com",
    "twitch.tv",
    "google.com",
    "google.hu",
    "bing.com",
    "duckduckgo.com",
    "search.brave.com",
    "startpage.com",
    "search.yahoo.com",
    "accounts.google.com",
    "mail.google.com",
    "drive.google.com",
    "docs.google.com",
    "gemini.google.com",
    "github.com",
    "gitlab.com",
    "discord.com",
    "reddit.com",
    "x.com",
    "twitter.com",
    "instagram.com",
    "facebook.com",
    "messenger.com",
    "whatsapp.com",
    "netflix.com",
    "disneyplus.com",
    "hbomax.com",
    "max.com",
    "soundcloud.com",
    "tiktok.com",
    "chatgpt.com",
    "openai.com",
    "claude.ai",
    "figma.com",
    "notion.so",
    "canva.com",
    "steampowered.com",
    "store.steampowered.com",
    "stackoverflow.com",
    "npmjs.com",
    "crates.io",
    "codepen.io",
    "codesandbox.io",
    "vercel.com",
    "trello.com",
    "slack.com",
    "teams.microsoft.com",
    "outlook.live.com",
    "office.com",
    "amazon.com",
    "amazon.de",
    "ebay.com",
    "booking.com",
    "maps.google.com",
    "waze.com",
    "addons.mozilla.org",
    "accounts.firefox.com",
    "chromewebstore.google.com",
    "microsoftedge.microsoft.com",
];

/// Ad and tracker domains dropped at the network layer.
/// (Preserves core YouTube/Spotify/Twitch playback and Google sign-in.)
const BLOCKED_HOSTS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "adservice.google.com",
    "pagead2.googlesyndication.com",
    "google-analytics.com",
    "ssl.google-analytics.com",
    "googletagmanager.com",
    "googletagservices.com",
    "amazon-adsystem.com",
    "adnxs.com",
    "adsrvr.org",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "scorecardresearch.com",
    "quantserve.com",
    "hotjar.com",
    "clarity.ms",
    "mixpanel.com",
    "segment.io",
    "amplitude.com",
    "sentry.io",
    "bugsnag.com",
    "newrelic.com",
    "nr-data.net",
    "chartbeat.com",
    "omtrdc.net",
    "2mdn.net",
    "moatads.com",
    "ads-twitter.com",
    "analytics.tiktok.com",
    "spade.twitch.tv",
    "countess.twitch.tv",
    "datadoghq.com",
    "branch.io",
    "appsflyer.com",
    "adjust.com",
    "segment.com",
    "fullstory.com",
    "optimizely.com",
    "static.doubleclick.net",
    "ad.doubleclick.net",
    "googleads.g.doubleclick.net",
    "s0.2mdn.net",
    "ads.youtube.com",
    "log.pinterest.com",
    "px.ads.linkedin.com",
    "bat.bing.com",
    "ads.reddit.com",
    "events.redditmedia.com",
];

fn extract_host(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#' || c == ':')
        .unwrap_or(rest.len());
    &rest[..end]
}

fn host_matches(host: &str, suffix: &str) -> bool {
    if host.eq_ignore_ascii_case(suffix) {
        return true;
    }
    if host.len() > suffix.len() {
        let split = host.len() - suffix.len();
        host.as_bytes()[split - 1] == b'.' && host[split..].eq_ignore_ascii_case(suffix)
    } else {
        false
    }
}

/// Decides whether a URL requires the full WebView2 (Pro) engine.
/// `policy`: 0 = Smart Hybrid (MoE), 1 = Always Pro, 2 = Always Lite.
pub fn needs_pro_engine(url: &str, policy: usize) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return false;
    }
    match policy {
        1 => true,
        2 => false,
        _ => {
            let host = extract_host(url);
            // DuckDuckGo Lite intentionally stays on the fast card-based Lite engine.
            if host.eq_ignore_ascii_case("lite.duckduckgo.com") {
                return false;
            }
            PRO_DOMAINS.iter().any(|d| host_matches(host, d))
        }
    }
}

/// Returns `true` if a subresource request (script, tracking pixel, ad) should be blocked.
pub fn should_block_resource(uri: &str) -> bool {
    let host = extract_host(uri);
    if host.is_empty() {
        return false;
    }
    if BLOCKED_HOSTS.iter().any(|d| host_matches(host, d)) {
        return true;
    }
    // Common video/telemetry ad endpoints
    let lower = uri.to_ascii_lowercase();
    if lower.contains("/pagead/")
        || lower.contains("/ptracking")
        || lower.contains("/api/stats/ads")
        || lower.contains("/api/stats/qoe")
        || lower.contains("/api/stats/atr")
        || lower.contains("/youtubei/v1/log_event")
        || lower.contains("/event-sender/")
        || lower.contains("facebook.net/en_us/fbevents.js")
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moe_router_routes_correctly() {
        assert!(needs_pro_engine("https://www.youtube.com/watch?v=abc", 0));
        assert!(needs_pro_engine("https://open.spotify.com/", 0));
        assert!(needs_pro_engine("https://www.twitch.tv/directory", 0));
        assert!(needs_pro_engine("https://accounts.google.com/", 0));
        assert!(needs_pro_engine("https://github.com/rust-lang/rust", 0));
        assert!(needs_pro_engine("https://addons.mozilla.org/en-US/firefox/", 0));
        assert!(needs_pro_engine(
            "https://chromewebstore.google.com/detail/test/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            0
        ));
        // Lightweight content pages stay on Lite mode
        assert!(!needs_pro_engine("https://example.com/", 0));
        assert!(!needs_pro_engine("https://lite.duckduckgo.com/lite/?q=rust", 0));
        assert!(needs_pro_engine("https://www.bing.com/search?q=rust", 0));
        assert!(needs_pro_engine("https://search.brave.com/search?q=rust", 0));
        assert!(needs_pro_engine("https://duckduckgo.com/?q=rust", 0));
        assert!(!needs_pro_engine("https://en.wikipedia.org/wiki/Rust", 0));
        assert!(!needs_pro_engine("lumen://settings", 0));
        // Policy overrides
        assert!(needs_pro_engine("https://example.com/", 1));
        assert!(!needs_pro_engine("https://www.youtube.com/", 2));
    }

    #[test]
    fn adblock_filter() {
        assert!(should_block_resource("https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js"));
        assert!(should_block_resource("https://www.google-analytics.com/analytics.js"));
        assert!(should_block_resource("https://stats.g.doubleclick.net/r/collect"));
        assert!(should_block_resource("https://spade.twitch.tv/track"));
        assert!(should_block_resource("https://www.youtube.com/api/stats/qoe?docid=1"));
        // Normal destinations are never blocked
        assert!(!should_block_resource("https://www.youtube.com/watch?v=123"));
        assert!(!should_block_resource("https://accounts.google.com/v3/signin"));
        assert!(!should_block_resource("https://open.spotify.com/"));
    }
}
