//! A GitHub accelerator prefix (`https://gh-proxy.org/`): the user's answer to a github.com that
//! is slow or blocked from where they are.
//!
//! Accelerators of this shape take a whole GitHub URL and put it after their own host, so a
//! request is `https://gh-proxy.org/https://github.com/storytold/photocraft/...`. Only GitHub's
//! hosts are rewritten: the release feed, the catalog and every other server keep going straight
//! to their own address, and a GitHub token is never sent to the accelerator (the transport drops
//! it whenever the request no longer goes to GitHub).

/// The hosts an accelerator serves. Anything else is left alone.
const GITHUB_HOSTS: [&str; 5] = ["github.com", "api.github.com", "raw.githubusercontent.com", "objects.githubusercontent.com", "codeload.github.com"];

/// The one thing a wrong accelerator address can be told.
pub const INVALID: &str = "Use the accelerator's address, like https://gh-proxy.org";

/// The accelerator to use, `Ok(None)` for going straight to GitHub, or why the text isn't one.
///
/// The prefix is glued in front of URLs this module builds, so anything that could re-point it is
/// refused rather than escaped: a query, a fragment, credentials, a percent-escape or a `.`/`..`
/// segment. The result always ends in `/`.
pub fn normalize(input: &str) -> Result<Option<String>, &'static str> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else { return Err(INVALID) };
    if scheme != "http" && scheme != "https" {
        return Err(INVALID);
    }
    if rest.is_empty() || rest.contains(['?', '#', '@', '\\', '%', ' ']) || rest.split('/').any(|part| matches!(part, "." | "..")) {
        return Err(INVALID);
    }
    let host = rest.split('/').next().unwrap_or_default();
    if !host.contains('.') {
        return Err(INVALID);
    }
    Ok(Some(format!("{scheme}://{}/", rest.trim_end_matches('/'))))
}

/// `url` as the accelerator serves it, or `None` when this isn't a GitHub URL it would carry.
pub fn rewrite(prefix: &str, url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    GITHUB_HOSTS.contains(&host).then(|| format!("{prefix}{url}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_address_means_github_directly() {
        assert_eq!(normalize(""), Ok(None));
        assert_eq!(normalize("   "), Ok(None));
    }

    #[test]
    fn an_accelerator_address_is_normalized_to_one_trailing_slash() {
        assert_eq!(normalize("https://gh-proxy.org").unwrap().as_deref(), Some("https://gh-proxy.org/"));
        assert_eq!(normalize("  https://gh-proxy.org/  ").unwrap().as_deref(), Some("https://gh-proxy.org/"));
        assert_eq!(normalize("https://v4.gh-proxy.org").unwrap().as_deref(), Some("https://v4.gh-proxy.org/"));
        // A path prefix is a real deployment shape, and keeps its folder.
        assert_eq!(normalize("https://proxy.example/gh").unwrap().as_deref(), Some("https://proxy.example/gh/"));
    }

    #[test]
    fn an_address_that_could_repoint_the_url_is_refused() {
        for bad in [
            "gh-proxy.org",
            "ftp://gh-proxy.org",
            "https://",
            "https://gh-proxy.org/?x=1",
            "https://gh-proxy.org/#frag",
            "https://user@gh-proxy.org",
            "https://gh-proxy.org/../elsewhere",
            "https://gh-proxy.org/./x",
            "https://gh-proxy.org/%2e%2e/",
            "https://gh-proxy.org/a b",
            "https://localhost",
        ] {
            assert!(normalize(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn only_github_hosts_are_rewritten() {
        const PREFIX: &str = "https://gh-proxy.org/";
        let release = "https://github.com/storytold/photocraft/releases/download/v0.6.0/photocraft-0.6.0-macos-universal.dmg";
        assert_eq!(
            rewrite(PREFIX, release).as_deref(),
            Some("https://gh-proxy.org/https://github.com/storytold/photocraft/releases/download/v0.6.0/photocraft-0.6.0-macos-universal.dmg")
        );
        assert_eq!(
            rewrite(PREFIX, "https://api.github.com/repos/storytold/photocraft/releases?per_page=100").as_deref(),
            Some("https://gh-proxy.org/https://api.github.com/repos/storytold/photocraft/releases?per_page=100")
        );
        // Everything that isn't GitHub's stays where it is.
        assert_eq!(rewrite(PREFIX, "https://getartcraft.com/launcher-catalog.toml"), None);
        assert_eq!(rewrite(PREFIX, "http://127.0.0.1:8787/release_info.json"), None);
        // A host that merely starts with github.com isn't GitHub.
        assert_eq!(rewrite(PREFIX, "https://github.com.evil.example/x"), None);
        assert_eq!(
            rewrite(PREFIX, "https://raw.githubusercontent.com/storytold/craft-launcher-assets/v1/x.jpg").as_deref(),
            Some("https://gh-proxy.org/https://raw.githubusercontent.com/storytold/craft-launcher-assets/v1/x.jpg")
        );
    }
}
