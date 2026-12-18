# Contributors in the About dialog

**About ▸ Contributors** credits everyone who contributed to ArtCraft Launcher, and **About ▸ Models** credits the AI models named in `Co-Authored-By` trailers.

## Decision

- Two files, both **compiled into the binary** by `crates/ui-egui/build.rs` (nothing is read from disk or the network at run time):
  - [`contributors/contributors.json`](../contributors/contributors.json): commit stats per GitHub username. Never hand-edit. Release builds regenerate it for the release commit (`.github/workflows/release.yml`, `credits` job, via `storytold/craft-common-actions/.github/workflows/refresh-contributors.yml@main`); the copy in the repository provides the baseline snapshot.
  - [`contributors/people.toml`](../contributors/people.toml): the names people chose for themselves. **Each contributor adds only their own entry**, in their own PR.
- Each contributor gets one line: GitHub username (always), display name (opt-in, or their synced GitHub profile name), real name (only if they opted in), merged PRs, commits, lines added, lines deleted, binary assets added, binary assets removed, first and last commit date.
- The list is shown as a table and sorts by name, PRs, commits, lines added, lines deleted, line delta, binary assets added/removed, first or last commit date. The name toggle cycles **Username → Display name → Real name**; a missing name falls back to `@username`. Alphabetical sorting is case-insensitive and ignores the `@`.

## Credit yourself

Add your entry to `contributors/people.toml` in a PR you commit yourself (every field optional):

```toml
[people.your-github-username]
real_name = "Your Name"
display_name = "Nickname"
sync_github_name = true   # use the name on your public GitHub profile as display name
```

Names show for entries committed by their own user (or by a maintainer with a `consent_source`). Delete your entry to remove your names. Git author names and emails are never recorded.
