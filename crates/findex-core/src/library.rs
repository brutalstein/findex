//! Where copies of GitHub repositories are kept for reading. Names only: no network, no Git.

use std::io;
use std::path::PathBuf;

/// A repository on github.com. Both parts are checked, so they are safe as directory names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Repository {
    owner: String,
    name: String,
}

fn is_part(part: &str, longest: usize) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    // Windows drops a final dot and reserves device names with any extension.
    let stem = part.split('.').next().unwrap_or_default();
    let numbered = |prefix: &str| {
        let digit = stem.strip_prefix(prefix);
        digit.is_some_and(|d| d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()))
    };
    let device =
        matches!(stem, "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt");
    (1..=longest).contains(&part.len())
        && part.chars().all(plain)
        && !part.starts_with(['.', '-'])
        && !part.ends_with('.')
        && !device
}

impl Repository {
    /// `owner/name` or a github.com address, with the branch of a `/tree/<branch>` address.
    /// GitHub ignores the case of both names, so they are kept in lower case.
    pub fn parse(text: &str) -> Option<(Self, Option<String>)> {
        let text = text.trim();
        let rest = match text.split_once("://") {
            Some(("https" | "http", rest)) => {
                let (host, path) = rest.split_once('/')?;
                matches!(host, "github.com" | "www.github.com").then_some(path)?
            }
            Some(_) => return None,
            None => text.strip_prefix("github.com/").unwrap_or(text),
        };
        let address = rest != text;
        let rest = rest.split(['?', '#']).next()?.trim_end_matches('/');
        let mut parts = rest.splitn(3, '/');
        let owner = parts.next()?.to_ascii_lowercase();
        let name = parts.next()?.to_ascii_lowercase();
        let name = name.strip_suffix(".git").unwrap_or(&name).to_owned();
        let more = parts.next();
        if !is_part(&owner, 39) || !is_part(&name, 100) || more.is_some() && !address {
            return None;
        }
        let branch = more.and_then(|more| more.strip_prefix("tree/"));
        // Git would read a leading dash as an option.
        if branch.is_some_and(|b| b.starts_with('-') || b.chars().any(char::is_control)) {
            return None;
        }
        Some((Self { owner, name }, branch.map(str::to_owned)))
    }

    pub fn address(&self) -> String {
        format!("https://github.com/{}/{}.git", self.owner, self.name)
    }

    /// The copy of the repository.
    pub fn directory(&self) -> io::Result<PathBuf> {
        Ok(library_dir()?.join(&self.owner).join(&self.name))
    }

    /// The map written for it. `~` is in no repository name, so nothing else can sit there.
    pub fn map_file(&self) -> io::Result<PathBuf> {
        let file = format!("{}~map.md", self.name);
        Ok(library_dir()?.join(&self.owner).join(file))
    }

    pub fn is_saved(&self) -> bool {
        self.directory().is_ok_and(|d| d.join(".git").is_dir())
    }
}

impl std::fmt::Display for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

pub fn library_dir() -> io::Result<PathBuf> {
    Ok(crate::cache_dir()?.join("repos"))
}

/// Every repository with a copy here, in name order.
pub fn saved_repositories() -> io::Result<Vec<Repository>> {
    let names = |dir: PathBuf| -> Vec<String> {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    };
    let library = library_dir()?;
    let mut found = Vec::new();
    for owner in names(library.clone()) {
        for name in names(library.join(&owner)) {
            let repository = Repository::parse(&format!("{owner}/{name}"));
            found.extend(repository.map(|(r, _)| r).filter(Repository::is_saved));
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn read(text: &str) -> Option<(String, Option<String>)> {
        Repository::parse(text).map(|(r, branch)| (r.to_string(), branch))
    }

    #[test]
    fn addresses_and_short_names_mean_the_same_repository() {
        for text in [
            "https://github.com/n8n-io/n8n",
            "https://github.com/n8n-io/n8n/",
            "https://www.github.com/N8N-io/n8n.git",
            "github.com/n8n-io/n8n",
            "n8n-io/n8n",
            "https://github.com/n8n-io/n8n/issues/12?a=b#c",
        ] {
            assert_eq!(read(text), Some(("n8n-io/n8n".into(), None)), "{text}");
        }
        let branch = read("https://github.com/a/b.c/tree/feature/x");
        assert_eq!(branch, Some(("a/b.c".into(), Some("feature/x".into()))));
    }

    #[test]
    fn nothing_else_becomes_a_path_or_an_option() {
        for text in [
            "",
            "n8n",
            "a/b/c",
            "../b",
            "a/..",
            "a/.git",
            "a/-b",
            "-a/b",
            "a/b\\c",
            "a/b c",
            "a/b.",
            "a/nul",
            "com1/b",
            "a/con.txt",
            "C:/Users",
            "C:\\x/y",
            "ssh://github.com/a/b",
            "file:///a/b",
            "https://github.com.evil.example/a/b",
            "https://user@github.com/a/b",
            "https://gitlab.com/a/b",
            "https://github.com/a/b/tree/--upload-pack=x",
            "ext::sh/x",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn the_map_cannot_collide_with_another_repository() {
        let (repository, _) = Repository::parse("a/b").expect("name");
        let map = repository.map_file().expect("path");
        let file = map
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        assert!(Repository::parse(&format!("a/{file}")).is_none());
        assert_eq!(map.parent(), repository.directory().expect("path").parent());
    }
}
