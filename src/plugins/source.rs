//! Where a plugin comes from: a GitHub repository, or with `--allow-any-host` any https or file git
//! URL, at a tag, a branch or a commit.

/// A git repository and what to fetch from it
#[derive(Clone)]
pub struct Source {
    /// `github` or `url`
    pub kind: &'static str,
    pub repo: Option<String>,
    pub url: String,
    pub reference: Option<String>,
}

impl Source {
    /// Parses `owner/repo[@REF]`, a GitHub URL, or another https or file URL when `any_host` is set
    pub fn parse(text: &str, any_host: bool) -> Result<Source, String> {
        if let Some((scheme, rest)) = text.split_once("://") {
            if !matches!(scheme, "https" | "file") {
                return Err(format!("unsupported source: {text}"));
            }
            let path_start = rest.find('/').unwrap_or(rest.len());
            let (location, reference) = match rest[path_start..].split_once('@') {
                Some((path, reference)) => (&rest[..path_start + path.len()], Some(reference)),
                None => (rest, None),
            };
            let reference = reference.map(valid_reference).transpose()?;
            if scheme == "https"
                && let Some(path) = location.strip_prefix("github.com/")
            {
                return Self::github(path, reference);
            }
            if !any_host {
                return Err(format!("only GitHub repositories are accepted without --allow-any-host: {text}"));
            }
            return Ok(Source { kind: "url", repo: None, url: format!("{scheme}://{location}"), reference });
        }
        let (repo, reference) = match text.split_once('@') {
            Some((repo, reference)) => (repo, Some(valid_reference(reference)?)),
            None => (text, None),
        };
        Self::github(repo, reference)
    }

    fn github(path: &str, reference: Option<String>) -> Result<Source, String> {
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, repo) = path.split_once('/').ok_or_else(|| format!("{path} is not owner/repo"))?;
        let name_ok = |s: &str, max: usize, extra: &[u8]| {
            (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
        };
        if !name_ok(owner, 39, b"-") || !name_ok(repo, 100, b"._-") {
            return Err(format!("{path} is not a valid GitHub owner/repo"));
        }
        Ok(Source {
            kind: "github",
            repo: Some(format!("{owner}/{repo}")),
            url: format!("https://github.com/{owner}/{repo}"),
            reference,
        })
    }

    /// Whether the reference is a full commit hash
    pub fn is_commit(&self) -> bool {
        self.reference.as_deref().is_some_and(is_commit)
    }
}

/// `url` as repositories are compared: without a closing `/` or `.git`, and for GitHub in
/// lowercase
pub fn normalized(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://github.com/") { lower } else { url.to_owned() }
}

/// Whether `text` is a full commit hash
pub fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_reference(reference: &str) -> Result<String, String> {
    let ok = !reference.is_empty()
        && !reference.starts_with('-')
        && reference.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/+-".contains(&b));
    if !ok {
        return Err(format!("invalid ref: {reference}"));
    }
    Ok(if is_commit(reference) { reference.to_ascii_lowercase() } else { reference.to_owned() })
}
