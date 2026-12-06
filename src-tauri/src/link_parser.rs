//! Link extraction.
//!
//! Takes any pasted text (chat exports, lists, messy notes) and returns an
//! ordered, de-duplicated list of supported YouTube / Instagram / TikTok links.
//! Everything else is ignored.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Youtube,
    Instagram,
    Tiktok,
}

/// What kind of item a link points at. Drives argument building and skips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    /// A single video / reel / post.
    Video,
    /// An explicit YouTube playlist (expanded into one job per entry).
    Playlist,
    /// A TikTok photo slideshow (not supported in v1, reported as Skipped).
    Photo,
    /// A TikTok short link whose media id is unknown until it is resolved.
    Short,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedLink {
    /// 1-based position in order of first appearance. Drives numbering.
    pub index: usize,
    pub platform: Platform,
    pub kind: LinkKind,
    /// Canonical, cleaned URL handed to yt-dlp.
    pub url: String,
    /// De-duplication key: platform + media id (or the URL for short links).
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParseResult {
    pub links: Vec<ParsedLink>,
    pub counts: HashMap<Platform, usize>,
    /// URL-like candidates that were dropped because they are unsupported or malformed.
    pub ignored: usize,
    /// Supported links dropped because the same media appeared earlier.
    pub duplicates: usize,
}

/// URL candidates: explicit schemes plus a few bare forms people paste.
/// A candidate runs over printable ASCII and stops at whitespace, quotes, `<`, `>`,
/// backticks and any non-ASCII character (emoji, «», Cyrillic text glued to a link).
static CANDIDATE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:https?://|www\.|youtu\.be/|v[mt]\.tiktok\.com/|(?:m\.|music\.)?youtube\.com/|instagram\.com/|tiktok\.com/)[\x21\x23-\x26\x28-\x3B\x3D\x3F-\x5F\x61-\x7E]+"#,
    )
    .expect("valid regex")
});

static YT_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{11}$").expect("valid regex"));
static YT_LIST_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{10,64}$").expect("valid regex"));
static IG_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{5,64}$").expect("valid regex"));
static TT_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{8,25}$").expect("valid regex"));
static TT_USER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^@[A-Za-z0-9_.-]{1,64}$").expect("valid regex"));
static TT_CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{4,32}$").expect("valid regex"));

/// Characters that commonly trail a URL in prose but are never part of it.
const TRAILING_PUNCT: &[char] = &[
    '.', ',', ';', ':', '!', '?', ')', ']', '}', '»', '"', '\'', '…', '>', '*',
];

/// Query parameters that only track the sharer and never change the media.
fn is_tracking_param(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        "si" | "igsh"
            | "igshid"
            | "feature"
            | "pp"
            | "is_from_webapp"
            | "_r"
            | "_t"
            | "sender_device"
            | "sender_web_id"
            | "web_id"
            | "img_index"
            | "fbclid"
            | "gclid"
    ) || n.starts_with("utm_")
}

/// Parse a block of text into supported links.
pub fn parse_links(text: &str) -> ParseResult {
    let mut links: Vec<ParsedLink> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut ignored = 0usize;
    let mut duplicates = 0usize;

    for m in CANDIDATE_RE.find_iter(text) {
        // Bare forms must start at a word boundary, so "notyoutube.com/x" or the
        // tail of an e-mail address is not picked up.
        let raw = m.as_str();
        if !raw.to_ascii_lowercase().starts_with("http") {
            if let Some(prev) = text[..m.start()].chars().next_back() {
                if prev.is_alphanumeric() || matches!(prev, '.' | '/' | '-' | '@' | '_') {
                    continue;
                }
            }
        }

        let trimmed = raw.trim_end_matches(TRAILING_PUNCT);
        match classify(trimmed) {
            Some((platform, kind, url, key)) => {
                if seen.insert(key.clone()) {
                    links.push(ParsedLink {
                        index: links.len() + 1,
                        platform,
                        kind,
                        url,
                        key,
                    });
                } else {
                    duplicates += 1;
                }
            }
            None => ignored += 1,
        }
    }

    let mut counts = HashMap::from([
        (Platform::Youtube, 0),
        (Platform::Instagram, 0),
        (Platform::Tiktok, 0),
    ]);
    for l in &links {
        *counts.entry(l.platform).or_insert(0) += 1;
    }

    ParseResult {
        links,
        counts,
        ignored,
        duplicates,
    }
}

/// Turn one candidate string into (platform, kind, canonical url, key).
fn classify(candidate: &str) -> Option<(Platform, LinkKind, String, String)> {
    if candidate.is_empty()
        || candidate.len() > 8192
        || candidate.chars().any(char::is_whitespace)
        || candidate.contains('\\')
    {
        return None;
    }
    let with_scheme = if candidate.to_ascii_lowercase().starts_with("http") {
        candidate.to_string()
    } else {
        format!("https://{candidate}")
    };
    let mut url = Url::parse(&with_scheme).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }

    // url lowercases the host already; drop www. / m. prefixes.
    let host_full = url.host_str()?.to_string();
    let host = host_full
        .strip_prefix("www.")
        .or_else(|| host_full.strip_prefix("m."))
        .unwrap_or(&host_full)
        .to_string();

    strip_tracking(&mut url);

    let segments: Vec<String> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).map(|p| p.to_string()).collect())
        .unwrap_or_default();
    let seg = |i: usize| segments.get(i).map(String::as_str);
    let query = |name: &str| {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    };

    match host.as_str() {
        "youtube.com" | "music.youtube.com" | "youtube-nocookie.com" => {
            let first = seg(0)?.to_ascii_lowercase();
            match first.as_str() {
                "watch" => yt_video(&query("v")?),
                "shorts" | "live" | "embed" | "v" | "e" => yt_video(seg(1)?),
                "playlist" => {
                    let list = query("list")?;
                    if !YT_LIST_RE.is_match(&list) {
                        return None;
                    }
                    Some((
                        Platform::Youtube,
                        LinkKind::Playlist,
                        format!("https://www.youtube.com/playlist?list={list}"),
                        format!("youtube-playlist:{list}"),
                    ))
                }
                _ => None,
            }
        }
        "youtu.be" => yt_video(seg(0)?),
        "instagram.com" | "instagr.am" => {
            // /reel/ID, /reels/ID, /p/ID, /tv/ID, optionally prefixed by a username.
            let id = match (seg(0), seg(1), seg(2)) {
                (Some(k), Some(id), _) if is_ig_kind(k) => id,
                (Some(_user), Some(k), Some(id)) if is_ig_kind(k) => id,
                _ => return None,
            };
            if !IG_ID_RE.is_match(id) {
                return None;
            }
            Some((
                Platform::Instagram,
                LinkKind::Video,
                format!("https://www.instagram.com/p/{id}/"),
                format!("instagram:{id}"),
            ))
        }
        "tiktok.com" => match (seg(0), seg(1), seg(2)) {
            (Some(user), Some(kind), Some(id))
                if TT_USER_RE.is_match(user) && TT_ID_RE.is_match(id) =>
            {
                let kind = kind.to_ascii_lowercase();
                let link_kind = match kind.as_str() {
                    "video" => LinkKind::Video,
                    "photo" => LinkKind::Photo,
                    _ => return None,
                };
                Some((
                    Platform::Tiktok,
                    link_kind,
                    format!("https://www.tiktok.com/{user}/{kind}/{id}"),
                    format!("tiktok:{id}"),
                ))
            }
            (Some("t"), Some(code), None) if TT_CODE_RE.is_match(code) => {
                tt_short(format!("https://www.tiktok.com/t/{code}/"))
            }
            _ => None,
        },
        "vm.tiktok.com" | "vt.tiktok.com" => match (seg(0), seg(1)) {
            (Some(code), None) if TT_CODE_RE.is_match(code) => {
                tt_short(format!("https://{host}/{code}/"))
            }
            _ => None,
        },
        _ => None,
    }
}

pub fn validate_links(links: Vec<ParsedLink>) -> Vec<ParsedLink> {
    let mut seen = HashSet::new();
    links
        .into_iter()
        .filter_map(|link| {
            let (platform, kind, url, key) = classify(&link.url)?;
            seen.insert(key.clone()).then_some(ParsedLink {
                index: 0,
                platform,
                kind,
                url,
                key,
            })
        })
        .enumerate()
        .map(|(index, link)| ParsedLink {
            index: index + 1,
            ..link
        })
        .collect()
}

pub fn is_youtube_video_id(id: &str) -> bool {
    YT_ID_RE.is_match(id)
}

#[cfg(test)]
#[test]
fn ipc_links_do_not_trust_platform_kind_or_key() {
    let link = |url: &str| ParsedLink {
        index: 99,
        platform: Platform::Instagram,
        kind: LinkKind::Playlist,
        url: url.into(),
        key: url.into(),
    };
    let links = validate_links(vec![
        link("https://127.0.0.1/video"),
        link("https://user:pass@youtube.com/watch?v=dQw4w9WgXcQ"),
        link("https://youtu.be/dQw4w9WgXcQ?si=tracking"),
        link("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
    ]);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].platform, Platform::Youtube);
    assert_eq!(links[0].kind, LinkKind::Video);
    assert_eq!(links[0].index, 1);
    assert_eq!(links[0].url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
}

fn is_ig_kind(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "reel" | "reels" | "p" | "tv"
    )
}

fn yt_video(id: &str) -> Option<(Platform, LinkKind, String, String)> {
    if !YT_ID_RE.is_match(id) {
        return None;
    }
    Some((
        Platform::Youtube,
        LinkKind::Video,
        format!("https://www.youtube.com/watch?v={id}"),
        format!("youtube:{id}"),
    ))
}

fn tt_short(url: String) -> Option<(Platform, LinkKind, String, String)> {
    let key = format!("tiktok-short:{}", url.to_ascii_lowercase());
    Some((Platform::Tiktok, LinkKind::Short, url, key))
}

fn strip_tracking(url: &mut Url) {
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| !is_tracking_param(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    url.set_fragment(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(text: &str) -> Vec<String> {
        parse_links(text).links.into_iter().map(|l| l.url).collect()
    }

    fn one(text: &str) -> ParsedLink {
        let r = parse_links(text);
        assert_eq!(
            r.links.len(),
            1,
            "expected exactly one link in {text:?}, got {:?}",
            r.links
        );
        r.links.into_iter().next().unwrap()
    }

    const BRIEF_EXAMPLE: &str = "unknown, [20.11.2026 13:23]
https://youtube.com/shorts/7xGhyy7yfTk?si=NwQz1bH8x0a9Kd2L

unknown, [20.11.2026 21:54]
https://youtube.com/shorts/r-TJ8U-iDUU?si=OiPq7Xz0aS1kLm3n

unknown, [20.11.2026 22:00]
https://youtube.com/shorts/NyTTq6pST_8?si=bB4kLp9QwErTyU12

unknown, [20.11.2026 22:05]
https://youtube.com/shorts/aB3dE5fG7hI?si=XyZ1234567890abc

unknown, [21.11.2026 09:12]
https://youtube.com/shorts/Qw3rTy_uI0p?si=Abc_defGhiJklMno

unknown, [21.11.2026 10:40]
https://youtube.com/shorts/Zx9-Cv8Bn7M?si=pPpPpPpPpPpPpPpP

unknown, [21.11.2026 11:01]
https://youtube.com/shorts/Lk5Jh4Gf3Ds?si=1q2w3e4r5t6y7u8i

unknown, [21.11.2026 12:30]
https://youtube.com/shorts/Mn0Bv9Cx8Za?si=zZzZzZzZzZzZzZzZ
";

    // ---- chat export ----

    #[test]
    fn brief_example_gives_exactly_eight_clean_links() {
        let r = parse_links(BRIEF_EXAMPLE);
        assert_eq!(r.links.len(), 8);
        assert_eq!(r.counts[&Platform::Youtube], 8);
        assert_eq!(r.counts[&Platform::Instagram], 0);
        assert_eq!(r.counts[&Platform::Tiktok], 0);
        assert_eq!(
            r.links[0].url,
            "https://www.youtube.com/watch?v=7xGhyy7yfTk"
        );
        assert_eq!(
            r.links[2].url,
            "https://www.youtube.com/watch?v=NyTTq6pST_8"
        );
        assert!(r.links.iter().all(|l| !l.url.contains("si=")));
        let idx: Vec<usize> = r.links.iter().map(|l| l.index).collect();
        assert_eq!(idx, (1..=8).collect::<Vec<_>>());
    }

    #[test]
    fn empty_and_plain_text_give_nothing() {
        assert!(parse_links("").links.is_empty());
        let r = parse_links("hello there, see you at 10:30. bye!");
        assert!(r.links.is_empty());
        assert_eq!(r.ignored, 0);
    }

    // ---- YouTube ----

    #[test]
    fn youtube_watch() {
        let l = one("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(l.platform, Platform::Youtube);
        assert_eq!(l.kind, LinkKind::Video);
        assert_eq!(l.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(l.key, "youtube:dQw4w9WgXcQ");
    }

    #[test]
    fn youtube_watch_with_extra_params_and_tracking() {
        let l = one("https://youtube.com/watch?feature=share&v=dQw4w9WgXcQ&t=42&pp=ygUE");
        assert_eq!(l.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    }

    #[test]
    fn youtube_mobile_host() {
        assert_eq!(
            one("https://m.youtube.com/watch?v=dQw4w9WgXcQ").key,
            "youtube:dQw4w9WgXcQ"
        );
    }

    #[test]
    fn youtube_music() {
        assert_eq!(
            one("https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=abc").url,
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
    }

    #[test]
    fn youtube_shorts() {
        assert_eq!(
            one("https://youtube.com/shorts/7xGhyy7yfTk?si=x").key,
            "youtube:7xGhyy7yfTk"
        );
    }

    #[test]
    fn youtube_live_and_embed() {
        assert_eq!(
            one("https://www.youtube.com/live/dQw4w9WgXcQ?si=1").key,
            "youtube:dQw4w9WgXcQ"
        );
        assert_eq!(
            one("https://www.youtube.com/embed/dQw4w9WgXcQ").key,
            "youtube:dQw4w9WgXcQ"
        );
    }

    #[test]
    fn youtu_be_short_link() {
        let l = one("https://youtu.be/dQw4w9WgXcQ?si=Nw12&t=5");
        assert_eq!(l.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    }

    #[test]
    fn bare_youtu_be_and_www_forms() {
        assert_eq!(
            urls("look youtu.be/dQw4w9WgXcQ and www.youtube.com/shorts/7xGhyy7yfTk").len(),
            2
        );
    }

    #[test]
    fn uppercase_host_is_normalized() {
        assert_eq!(
            one("HTTPS://WWW.YOUTUBE.COM/watch?v=dQw4w9WgXcQ").key,
            "youtube:dQw4w9WgXcQ"
        );
    }

    #[test]
    fn watch_with_list_downloads_only_the_video() {
        let l = one(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
        );
        assert_eq!(l.kind, LinkKind::Video);
        assert_eq!(l.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    }

    #[test]
    fn youtube_playlist_kept() {
        let l =
            one("https://www.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG&si=zz");
        assert_eq!(l.kind, LinkKind::Playlist);
        assert_eq!(
            l.url,
            "https://www.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG"
        );
    }

    #[test]
    fn youtube_channel_and_home_are_ignored() {
        let r = parse_links("https://www.youtube.com/@somechannel https://youtube.com/ https://www.youtube.com/feed/subscriptions");
        assert!(r.links.is_empty());
        assert_eq!(r.ignored, 3);
    }

    #[test]
    fn youtube_bad_id_is_ignored() {
        assert!(
            parse_links("https://youtu.be/short https://youtube.com/watch?v=")
                .links
                .is_empty()
        );
    }

    #[test]
    fn shorts_and_watch_forms_are_duplicates() {
        let r = parse_links(
            "https://youtube.com/shorts/7xGhyy7yfTk?si=a\nhttps://www.youtube.com/watch?v=7xGhyy7yfTk\nhttps://youtu.be/7xGhyy7yfTk",
        );
        assert_eq!(r.links.len(), 1);
        assert_eq!(r.duplicates, 2);
    }

    // ---- Instagram ----

    #[test]
    fn instagram_reel() {
        let l = one("https://www.instagram.com/reel/C1a2B3c4D5e/?igsh=MWQ1ZGUxMzBkMA==");
        assert_eq!(l.platform, Platform::Instagram);
        assert_eq!(l.url, "https://www.instagram.com/p/C1a2B3c4D5e/");
        assert_eq!(l.key, "instagram:C1a2B3c4D5e");
    }

    #[test]
    fn instagram_reels_post_and_tv() {
        assert_eq!(
            one("https://instagram.com/reels/C1a2B3c4D5e").key,
            "instagram:C1a2B3c4D5e"
        );
        assert_eq!(
            one("https://www.instagram.com/p/CxYz123AbC_/?img_index=1").key,
            "instagram:CxYz123AbC_"
        );
        assert_eq!(
            one("https://www.instagram.com/tv/B8abcDEFghi/").key,
            "instagram:B8abcDEFghi"
        );
    }

    #[test]
    fn instagram_with_username_prefix() {
        assert_eq!(
            one("https://www.instagram.com/some.user/reel/C1a2B3c4D5e/").key,
            "instagram:C1a2B3c4D5e"
        );
        assert_eq!(
            one("https://www.instagram.com/some_user/p/CxYz123AbC_/").key,
            "instagram:CxYz123AbC_"
        );
    }

    #[test]
    fn instagram_reel_and_post_forms_are_duplicates() {
        let r = parse_links(
            "https://www.instagram.com/reel/C1a2B3c4D5e/ https://instagram.com/p/C1a2B3c4D5e",
        );
        assert_eq!(r.links.len(), 1);
    }

    #[test]
    fn instagram_profiles_and_stories_ignored() {
        let r = parse_links("https://www.instagram.com/some.user/ https://www.instagram.com/stories/some.user/3141592653589793/");
        assert!(r.links.is_empty());
    }

    // ---- TikTok ----

    #[test]
    fn tiktok_video() {
        let l = one("https://www.tiktok.com/@some.user/video/7301234567890123456?is_from_webapp=1&sender_device=pc");
        assert_eq!(l.platform, Platform::Tiktok);
        assert_eq!(l.kind, LinkKind::Video);
        assert_eq!(
            l.url,
            "https://www.tiktok.com/@some.user/video/7301234567890123456"
        );
        assert_eq!(l.key, "tiktok:7301234567890123456");
    }

    #[test]
    fn tiktok_mobile_host() {
        assert_eq!(
            one("https://m.tiktok.com/@user/video/7301234567890123456?_r=1&_t=8abc").url,
            "https://www.tiktok.com/@user/video/7301234567890123456"
        );
    }

    #[test]
    fn tiktok_photo_is_flagged() {
        let l = one("https://www.tiktok.com/@user/photo/7301234567890123456");
        assert_eq!(l.kind, LinkKind::Photo);
    }

    #[test]
    fn tiktok_vm_short_link() {
        let l = one("https://vm.tiktok.com/ZMabc123/");
        assert_eq!(l.kind, LinkKind::Short);
        assert_eq!(l.url, "https://vm.tiktok.com/ZMabc123/");
        assert_eq!(l.key, "tiktok-short:https://vm.tiktok.com/zmabc123/");
    }

    #[test]
    fn tiktok_vt_and_t_short_links() {
        assert_eq!(
            one("vt.tiktok.com/ZSxyz789").url,
            "https://vt.tiktok.com/ZSxyz789/"
        );
        assert_eq!(
            one("https://www.tiktok.com/t/ZT8abcDEF/").url,
            "https://www.tiktok.com/t/ZT8abcDEF/"
        );
    }

    #[test]
    fn bare_vm_tiktok() {
        assert_eq!(urls("sent you vm.tiktok.com/ZMabc123 lol").len(), 1);
    }

    #[test]
    fn tiktok_profile_ignored() {
        assert!(parse_links("https://www.tiktok.com/@some.user")
            .links
            .is_empty());
    }

    // ---- extraction details ----

    #[test]
    fn trailing_punctuation_is_stripped() {
        let r = parse_links(
            "see (https://youtu.be/dQw4w9WgXcQ), and https://www.youtube.com/shorts/7xGhyy7yfTk. Also «https://vm.tiktok.com/ZMabc123/»!",
        );
        assert_eq!(r.links.len(), 3);
        assert_eq!(r.links[0].key, "youtube:dQw4w9WgXcQ");
        assert_eq!(r.links[1].key, "youtube:7xGhyy7yfTk");
    }

    #[test]
    fn quotes_and_angle_brackets_stop_urls() {
        let r = parse_links(
            r#"<a href="https://youtu.be/dQw4w9WgXcQ">x</a> <https://youtu.be/7xGhyy7yfTk>"#,
        );
        assert_eq!(r.links.len(), 2);
    }

    #[test]
    fn links_glued_to_text_without_spaces_between_lines() {
        let r =
            parse_links("1) https://youtu.be/dQw4w9WgXcQ\r\n2) https://youtu.be/7xGhyy7yfTk\r\n");
        assert_eq!(r.links.len(), 2);
    }

    #[test]
    fn unsupported_sites_are_counted_as_ignored() {
        let r = parse_links(
            "https://example.com/video https://vimeo.com/123456 https://youtu.be/dQw4w9WgXcQ",
        );
        assert_eq!(r.links.len(), 1);
        assert_eq!(r.ignored, 2);
    }

    #[test]
    fn lookalike_hosts_are_rejected() {
        let r = parse_links("https://notyoutube.com/watch?v=dQw4w9WgXcQ https://youtube.com.evil.io/watch?v=dQw4w9WgXcQ");
        assert!(r.links.is_empty());
    }

    #[test]
    fn bare_form_inside_a_word_is_not_matched() {
        assert!(
            parse_links("mail me at bob@youtube.com/watch?v=dQw4w9WgXcQ")
                .links
                .is_empty()
        );
    }

    #[test]
    fn mixed_platforms_keep_order_and_counts() {
        let r = parse_links(
            "tt: https://vm.tiktok.com/ZMabc123/\nyt: https://youtu.be/dQw4w9WgXcQ\nig: https://www.instagram.com/reel/C1a2B3c4D5e/\nyt again https://youtube.com/shorts/dQw4w9WgXcQ",
        );
        let platforms: Vec<Platform> = r.links.iter().map(|l| l.platform).collect();
        assert_eq!(
            platforms,
            vec![Platform::Tiktok, Platform::Youtube, Platform::Instagram]
        );
        assert_eq!(r.counts[&Platform::Youtube], 1);
        assert_eq!(r.counts[&Platform::Instagram], 1);
        assert_eq!(r.counts[&Platform::Tiktok], 1);
        assert_eq!(r.duplicates, 1);
        assert_eq!(r.links[2].index, 3);
    }

    #[test]
    fn http_scheme_and_fragment() {
        assert_eq!(
            one("http://youtu.be/dQw4w9WgXcQ#t=10").url,
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
    }

    #[test]
    fn utm_params_removed_from_short_links() {
        assert_eq!(
            one("https://vm.tiktok.com/ZMabc123/?utm_source=copy&utm_medium=android").url,
            "https://vm.tiktok.com/ZMabc123/"
        );
    }

    #[test]
    fn unicode_text_around_links() {
        let r = parse_links("Привет! Смотри 👉https://youtu.be/dQw4w9WgXcQ👈 שלום https://www.instagram.com/p/CxYz123AbC_/");
        assert_eq!(r.links.len(), 2);
        assert_eq!(r.links[0].key, "youtube:dQw4w9WgXcQ");
        assert_eq!(r.links[1].key, "instagram:CxYz123AbC_");
    }

    #[test]
    fn large_input_is_fast_and_deduplicated() {
        let mut text = String::new();
        for i in 0..2000 {
            text.push_str(&format!(
                "[{i}] https://youtube.com/shorts/{:011}?si=x\n",
                i % 500
            ));
        }
        let r = parse_links(&text);
        assert_eq!(r.links.len(), 500);
        assert_eq!(r.duplicates, 1500);
    }
}
