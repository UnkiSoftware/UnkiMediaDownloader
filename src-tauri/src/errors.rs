//! Raw yt-dlp error → one friendly line that suggests the fix.
//! The raw error always stays in the full log.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Unavailable,
    InstagramLogin,
    AgeRestricted,
    /// HTTP 403, "Unsupported URL", broken extractor: update yt-dlp and retry once.
    SiteChanged,
    /// Disk full or folder not writable: the batch pauses.
    DiskWrite,
    /// Cookie database locked (Chrome open) or unreadable.
    Cookies,
    /// Temporary network problem: retried once.
    Network,
    PhotoPost,
    Unknown,
}

impl ErrorKind {
    /// i18n key used by the UI (`errors.<key>` in `src/i18n/*.json`).
    pub fn i18n_key(self) -> &'static str {
        match self {
            ErrorKind::Unavailable => "unavailable",
            ErrorKind::InstagramLogin => "instagram_login",
            ErrorKind::AgeRestricted => "age_restricted",
            ErrorKind::SiteChanged => "site_changed",
            ErrorKind::DiskWrite => "disk_write",
            ErrorKind::Cookies => "cookies",
            ErrorKind::Network => "network",
            ErrorKind::PhotoPost => "photo_post",
            ErrorKind::Unknown => "unknown",
        }
    }

    /// English fallback message (the UI translates by `i18n_key`).
    pub fn message(self) -> &'static str {
        match self {
            ErrorKind::Unavailable => "Video unavailable (private, deleted or blocked in your country)",
            ErrorKind::InstagramLogin => {
                "Instagram wants a login. Turn on 'Cookies from browser' in Settings and try again"
            }
            ErrorKind::AgeRestricted => "Age-restricted. Turn on 'Cookies from browser' in Settings",
            ErrorKind::SiteChanged => "The site refused the request or changed. Check for tool updates and retry.",
            ErrorKind::DiskWrite => "Can't write to the folder. Pick another folder",
            ErrorKind::Cookies => {
                "Couldn't read browser cookies. Close Chrome completely, or pick Firefox in Settings"
            }
            ErrorKind::Network => "Network problem. Check your connection and press Retry failed",
            ErrorKind::PhotoPost => "Photo posts are not supported yet",
            ErrorKind::Unknown => "Download failed. Open the row to see the details",
        }
    }

    pub fn is_retryable(self) -> bool {
        matches!(self, ErrorKind::Network | ErrorKind::SiteChanged)
    }
}

/// Classify a raw error line (or the concatenated error lines) from yt-dlp.
pub fn classify(raw: &str) -> ErrorKind {
    let s = raw.to_ascii_lowercase();
    let has = |needle: &str| s.contains(needle);

    if has("no space left")
        || has("disk full")
        || has("errno 28")
        || has("not enough space")
        || has("permission denied")
        || has("access is denied")
        || has("errno 13")
        || has("unable to open for writing")
        || has("read-only file system")
    {
        // "Permission denied" from the cookie database is a cookie problem, not a disk one.
        if has("cookie") {
            return ErrorKind::Cookies;
        }
        return ErrorKind::DiskWrite;
    }
    if has("could not copy chrome cookie database")
        || has("failed to decrypt with dpapi")
        || (has("could not find") && has("cookies database"))
        || has("cookies-from-browser")
        || has("failed to load cookies")
    {
        return ErrorKind::Cookies;
    }
    if has("sign in to confirm your age")
        || has("age-restricted")
        || has("age restricted")
        || has("inappropriate for some users")
    {
        return ErrorKind::AgeRestricted;
    }
    if has("[instagram]")
        && (has("login")
            || has("log in")
            || has("rate-limit")
            || has("rate limit")
            || has("cookies")
            || has("requested content is not available")
            || has("401"))
    {
        return ErrorKind::InstagramLogin;
    }
    if has("[tiktok]") && (has("photo") || has("slideshow")) {
        return ErrorKind::PhotoPost;
    }
    if has("video unavailable")
        || has("private video")
        || has("this video is private")
        || has("has been removed")
        || has("been terminated")
        || has("not available in your country")
        || has("blocked it in your country")
        || has("geo restrict")
        || has("geo-restrict")
        || has("http error 404")
        || has("video is not available")
        || has("this post may have been deleted")
        || has("members-only")
        || has("join this channel")
    {
        return ErrorKind::Unavailable;
    }
    if has("http error 403")
        || has("unsupported url")
        || has("unable to extract")
        || has("please report this issue")
        || has("nsig extraction failed")
        || has("signature extraction failed")
        || has("sign in to confirm you're not a bot")
        || has("sign in to confirm you’re not a bot")
        || has("requested format is not available")
    {
        return ErrorKind::SiteChanged;
    }
    if has("timed out")
        || has("timeout")
        || has("connection reset")
        || has("connection refused")
        || has("connection aborted")
        || has("getaddrinfo failed")
        || has("name or service not known")
        || has("temporary failure in name resolution")
        || has("network is unreachable")
        || has("unable to download webpage")
        || has("incompleteread")
        || has("ssl:")
        || has("http error 5")
        || has("remote end closed connection")
    {
        return ErrorKind::Network;
    }
    ErrorKind::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_errors() {
        assert_eq!(
            classify("ERROR: [youtube] abc: Video unavailable"),
            ErrorKind::Unavailable
        );
        assert_eq!(
            classify("ERROR: [youtube] abc: Private video. Sign in if you've been granted access"),
            ErrorKind::Unavailable
        );
        assert_eq!(
            classify("ERROR: [youtube] abc: Sign in to confirm your age. This video may be inappropriate for some users."),
            ErrorKind::AgeRestricted
        );
        assert_eq!(
            classify("ERROR: [Instagram] C1a2: Requested content is not available, rate-limit reached or login required"),
            ErrorKind::InstagramLogin
        );
        assert_eq!(
            classify("ERROR: unable to download video data: HTTP Error 403: Forbidden"),
            ErrorKind::SiteChanged
        );
        assert_eq!(
            classify("ERROR: Unsupported URL: https://x"),
            ErrorKind::SiteChanged
        );
        assert_eq!(
            classify("ERROR: unable to write data: [Errno 28] No space left on device"),
            ErrorKind::DiskWrite
        );
        assert_eq!(
            classify("ERROR: Could not copy Chrome cookie database. See ..."),
            ErrorKind::Cookies
        );
        assert_eq!(
            classify("ERROR: [youtube] abc: Unable to download webpage: timed out"),
            ErrorKind::Network
        );
        assert_eq!(
            classify("ERROR: something new and weird"),
            ErrorKind::Unknown
        );
    }
}
