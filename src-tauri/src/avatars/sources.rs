//! Maps an avatar subject to an ordered chain of candidates (cache key + how
//! to fetch). The first candidate that yields an image wins.

use sha2::{Digest, Sha256};

use super::cache::hex;
use crate::ipc::types::{AvatarMode, AvatarSubject, ForgeKind};

const NOREPLY_DOMAIN: &str = "users.noreply.github.com";
const MAX_EMAIL: usize = 254;

/// Base URLs of the avatar providers (injectable for tests).
#[derive(Debug, Clone)]
pub struct Sources {
    pub github_avatars: String,
    pub github_web: String,
    pub github_api: String,
    pub gravatar: String,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            github_avatars: "https://avatars.githubusercontent.com".into(),
            github_web: "https://github.com".into(),
            github_api: crate::forge::github::API_BASE.into(),
            gravatar: "https://www.gravatar.com".into(),
        }
    }
}

/// The forge a repository's commits can be matched against.
#[derive(Clone)]
pub struct RepoForge {
    pub kind: ForgeKind,
    /// Web host (`github.com`, `gitlab.com`, ...).
    pub host: String,
    pub owner: String,
    pub name: String,
    /// API token for the host, if any. Never logged.
    pub token: Option<String>,
    /// GitLab base URL (`https://<host>`); tests point it at a mock server.
    pub gitlab_base: String,
}

impl std::fmt::Debug for RepoForge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepoForge")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// How to get the image of one candidate.
#[derive(Debug, Clone)]
pub(super) enum Fetch {
    /// The URL serves the image.
    Image(String),
    /// A JSON lookup whose answer names the image URL.
    Lookup(Lookup),
}

#[derive(Clone)]
pub(super) enum Lookup {
    /// `GET /repos/{o}/{n}/commits?author=<email>`: `[0].author.avatar_url`.
    GithubCommits { url: String, token: Option<String> },
    /// `GET /api/v4/avatar?email=<email>`: `avatar_url`.
    Gitlab { url: String },
}

impl std::fmt::Debug for Lookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Lookup::GithubCommits { .. } => "GithubCommits",
            Lookup::Gitlab { .. } => "Gitlab",
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub key: String,
    pub fetch: Fetch,
}

/// `^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$`
fn valid_login(login: &str) -> bool {
    let b = login.as_bytes();
    !b.is_empty()
        && b.len() <= 39
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}

fn normalize_email(email: &str) -> Option<String> {
    let e = email.trim().to_lowercase();
    let mut parts = e.split('@');
    let (local, domain) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || local.is_empty() || domain.is_empty() || e.len() > MAX_EMAIL {
        return None;
    }
    Some(e)
}

/// The avatar URL of a GitHub noreply address, `None` for any other address.
fn noreply(sources: &Sources, email: &str, size: u32) -> Option<Option<String>> {
    let (local, domain) = email.split_once('@')?;
    if domain != NOREPLY_DOMAIN {
        return None;
    }
    Some(match local.split_once('+') {
        Some((id, login))
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && valid_login(login) =>
        {
            Some(format!("{}/u/{id}?s={size}&v=4", sources.github_avatars))
        }
        None if valid_login(local) => {
            Some(format!("{}/{local}.png?size={size}", sources.github_web))
        }
        _ => None,
    })
}

fn gravatar(sources: &Sources, email: &str, size: u32) -> Candidate {
    let hash = hex(&Sha256::digest(email.as_bytes()));
    Candidate {
        key: format!("email:{email}"),
        fetch: Fetch::Image(format!("{}/avatar/{hash}?s={size}&d=404", sources.gravatar)),
    }
}

fn with_query(base: &str, pairs: &[(&str, &str)]) -> Option<String> {
    let mut url = reqwest::Url::parse(base).ok()?;
    url.query_pairs_mut().extend_pairs(pairs);
    Some(url.into())
}

/// The account lookup of `email` on the repository's forge.
fn forge_lookup(sources: &Sources, forge: &RepoForge, email: &str, size: u32) -> Option<Candidate> {
    match forge.kind {
        ForgeKind::Github => Some(Candidate {
            key: format!(
                "github-author:{}/{}:{email}",
                forge.owner.to_lowercase(),
                forge.name.to_lowercase()
            ),
            fetch: Fetch::Lookup(Lookup::GithubCommits {
                url: with_query(
                    &format!(
                        "{}/repos/{}/{}/commits",
                        sources.github_api, forge.owner, forge.name
                    ),
                    &[("author", email), ("per_page", "1")],
                )?,
                token: forge.token.clone(),
            }),
        }),
        ForgeKind::Gitlab => Some(Candidate {
            key: format!("gitlab:{}:{email}", forge.host.to_lowercase()),
            fetch: Fetch::Lookup(Lookup::Gitlab {
                url: with_query(
                    &format!("{}/api/v4/avatar", forge.gitlab_base),
                    &[("email", email), ("size", &size.to_string())],
                )?,
            }),
        }),
    }
}

/// Candidates to try in order; empty when the subject gets no avatar in this
/// mode (invalid input, or nothing allowed to answer for it).
pub(super) fn resolve(
    sources: &Sources,
    mode: AvatarMode,
    subject: &AvatarSubject,
    forge: Option<&RepoForge>,
    size: u32,
) -> Vec<Candidate> {
    let email = match subject {
        AvatarSubject::GithubLogin { login } => {
            let login = login.trim();
            if !valid_login(login) {
                return Vec::new();
            }
            return vec![Candidate {
                key: format!("github:{}", login.to_lowercase()),
                fetch: Fetch::Image(format!("{}/{login}.png?size={size}", sources.github_web)),
            }];
        }
        AvatarSubject::Email { email } | AvatarSubject::RepoAuthor { email, .. } => email,
    };
    let Some(email) = normalize_email(email) else {
        return Vec::new();
    };
    if let Some(url) = noreply(sources, &email, size) {
        return url
            .map(|url| Candidate {
                key: format!("email:{email}"),
                fetch: Fetch::Image(url),
            })
            .into_iter()
            .collect();
    }
    let mut out: Vec<Candidate> = forge
        .and_then(|f| forge_lookup(sources, f, &email, size))
        .into_iter()
        .collect();
    if mode == AvatarMode::GithubAndGravatar {
        out.push(gravatar(sources, &email, size));
    }
    out
}

/// Whether the image URL a lookup returned may be fetched: https (or the
/// lookup's own origin, for tests), and Gravatar only when it is allowed.
pub(super) fn image_url_allowed(image: &str, lookup_url: &str, mode: AvatarMode) -> bool {
    let (Ok(img), Ok(api)) = (reqwest::Url::parse(image), reqwest::Url::parse(lookup_url)) else {
        return false;
    };
    let same_origin = img.origin() == api.origin();
    if img.scheme() != "https" && !same_origin {
        return false;
    }
    let host = img.host_str().unwrap_or("").to_ascii_lowercase();
    let is_gravatar = host == "gravatar.com" || host.ends_with(".gravatar.com");
    !is_gravatar || mode == AvatarMode::GithubAndGravatar
}

/// Adds the pixel size to a GitHub avatar URL (`?v=4` -> `?v=4&s=64`).
pub(super) fn sized_github_avatar(url: &str, size: u32) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut u) => {
            u.query_pairs_mut().append_pair("s", &size.to_string());
            u.into()
        }
        Err(_) => url.to_string(),
    }
}
