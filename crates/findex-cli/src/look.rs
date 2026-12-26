//! `findex look`: keep a GitHub repository here for reading, indexed and mapped.
//!
//! The only command that uses the network, and only through the user's own Git. The copy is
//! one commit deep and holds no submodules or LFS files. Nothing from it is ever run.

use findex_core::{library_dir, saved_repositories, storage_dir, Repository};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const USAGE: &str =
    "usage: findex look <github-address | owner/name> [question or issue text...]
       findex look <repository> --ref <branch | tag | full commit id>
       findex look                       list the saved repositories
       findex look --update <owner/name> fetch the newest commit
       findex look --remove <owner/name> delete the copy, its map and its index";

/// Free space asked for before a download. GitHub does not say how large a checkout will be;
/// n8n, a large one, needs about 1 GB with its index.
const ROOM: u64 = 3 << 30;

pub fn run(args: &[String]) -> Result<()> {
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    // Only right after the name: later words belong to the question.
    let mut wanted = None;
    if args.get(1) == Some(&"--ref") {
        wanted = Some(args.get(2).ok_or(USAGE)?.to_string());
        args.drain(1..3);
    }
    match args.as_slice() {
        [] | ["--list"] => list(),
        ["--update", name] => {
            let (repository, _) = parse(name)?;
            update(&repository)?;
            prepare(&repository)?;
            present(&repository)
        }
        ["--remove", name] => remove(&parse(name)?.0),
        [flag, ..] if flag.starts_with('-') => Err(USAGE.into()),
        [name, question @ ..] => {
            let (repository, branch) = parse(name)?;
            let wanted = wanted.or(branch);
            if wanted
                .as_deref()
                .is_some_and(|w| w.is_empty() || w.starts_with('-'))
            {
                return Err(USAGE.into());
            }
            if !repository.is_saved() {
                fetch(&repository, wanted.as_deref())?;
                prepare(&repository)?;
            } else if let Some(wanted) = wanted {
                let current = version(&repository.directory()?)?;
                if current != wanted {
                    return Err(format!(
                        "{repository} is saved at {current}; run `findex look --remove {repository}` first"
                    )
                    .into());
                }
            }
            if question.is_empty() {
                return present(&repository);
            }
            let task = question.join(" ");
            let root = root(&repository)?;
            let report = findex_index::context(&root, &task, 2000)?;
            print!("{}", report.render());
            println!("paths are inside {}", shown(&root));
            Ok(())
        }
    }
}

fn parse(name: &str) -> Result<(Repository, Option<String>)> {
    Repository::parse(name).ok_or_else(|| {
        format!("not a GitHub repository: {name} (use owner/name or https://github.com/owner/name)")
            .into()
    })
}

/// The copy as every other command names it: an index belongs to one spelling of a path.
fn root(repository: &Repository) -> Result<PathBuf> {
    Ok(findex_core::project_root(&repository.directory()?)?)
}

/// A path as people write it, without the `\\?\` of a canonical Windows path.
fn shown(path: &Path) -> String {
    let path = path.display().to_string();
    path.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(path)
}

/// Git, limited to HTTPS and to what is asked: no prompt, no hook, no other program.
fn command(directory: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(directory)
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
        ])
        .args(["-c", "core.longpaths=true", "-c", "core.symlinks=false"])
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .stdin(Stdio::null());
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        git.env_remove(name);
    }
    git
}

fn checked(output: std::io::Result<std::process::Output>) -> Result<String> {
    let output = output.map_err(|err| format!("cannot run git: {err}; `findex look` needs Git"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git failed: {}", error.trim()).into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn git<S: AsRef<OsStr>>(directory: &Path, args: &[S]) -> Result<String> {
    checked(command(directory).args(args).output())
}

/// The branch a copy follows, or the tag or commit it is fixed at.
fn version(directory: &Path) -> Result<String> {
    let branch = git(directory, &["branch", "--show-current"])?;
    if branch.is_empty() {
        return git(directory, &["config", "--get", FIXED]);
    }
    Ok(branch)
}

/// Where a copy without a branch keeps the tag or commit it was asked for.
const FIXED: &str = "findex.ref";

/// Download one commit into `partial`: a branch, a tag, or the default branch.
fn download(address: &str, wanted: Option<&str>, library: &Path, partial: &Path) -> Result<()> {
    const CONFIG: [&str; 2] = ["core.autocrlf=false", "core.longpaths=true"];
    let commit = wanted.filter(|w| w.len() == 40 && w.chars().all(|c| c.is_ascii_hexdigit()));
    if let Some(commit) = commit {
        // `git clone` takes names only.
        checked(
            command(library)
                .args(["init", "--quiet"])
                .arg(partial)
                .output(),
        )?;
        for (key, value) in CONFIG.iter().filter_map(|pair| pair.split_once('=')) {
            git(partial, &["config", key, value])?;
        }
        git(partial, &["remote", "add", "origin", address])?;
        git(
            partial,
            &[
                "fetch",
                "--quiet",
                "--depth",
                "1",
                "--no-tags",
                "origin",
                commit,
            ],
        )?;
        git(partial, &["checkout", "--quiet", "--detach", "FETCH_HEAD"])?;
    } else {
        let mut clone = command(library);
        clone.args(["clone", "--quiet", "--depth", "1", "--no-tags"]);
        for pair in CONFIG {
            clone.args(["--config", pair]);
        }
        if let Some(name) = wanted {
            clone.args(["--branch", name]);
        }
        checked(clone.arg("--").arg(address).arg(partial).output())?;
    }
    if git(partial, &["branch", "--show-current"])?.is_empty() {
        git(partial, &["config", FIXED, wanted.unwrap_or("HEAD")])?;
        // Marks the commit as downloaded, so that only later ones count as local work.
        git(
            partial,
            &["update-ref", "refs/remotes/origin/fixed", "HEAD"],
        )?;
    }
    Ok(())
}

fn fetch(repository: &Repository, wanted: Option<&str>) -> Result<()> {
    let library = library_dir()?;
    let target = repository.directory()?;
    let owner = target.parent().ok_or("no library directory")?;
    std::fs::create_dir_all(owner)?;
    let free = fs4::available_space(&library)?;
    if free < ROOM {
        return Err(format!(
            "only {} MB free on the disk that holds {}; `findex look` wants {} MB",
            free >> 20,
            shown(&library),
            ROOM >> 20
        )
        .into());
    }
    // Moved into place when whole, so an interrupted download is never taken for a copy.
    let partial = library.join(format!("~{}", std::process::id()));
    discard(&partial)?;
    eprintln!("Fetching {} (newest commit only)", repository.address());
    let done = download(&repository.address(), wanted, &library, &partial)
        .and_then(|()| Ok(std::fs::rename(&partial, &target)?));
    if done.is_err() {
        discard(&partial)?;
    }
    done
}

/// Git keeps its objects read-only, which stops a plain removal on some Windows file systems.
fn discard(directory: &Path) -> Result<()> {
    if !directory.exists() || std::fs::remove_dir_all(directory).is_ok() {
        return Ok(());
    }
    let mut open = vec![directory.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                open.push(entry.path());
            } else if kind.is_file() {
                let mut permissions = entry.metadata()?.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                std::fs::set_permissions(entry.path(), permissions)?;
            }
        }
    }
    Ok(std::fs::remove_dir_all(directory)?)
}

/// Someone may have worked in the copy; their changes are not Findex's to throw away.
fn refuse_if_edited(repository: &Repository) -> Result<()> {
    let directory = repository.directory()?;
    let changes = git(&directory, &["status", "--porcelain"])?;
    let local = git(
        &directory,
        &[
            "log",
            "--oneline",
            "HEAD",
            "--branches",
            "--not",
            "--remotes",
        ],
    )?;
    let stashed = git(&directory, &["stash", "list"])?;
    if changes.is_empty() && local.is_empty() && stashed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} holds changes made there; move them elsewhere or delete the folder yourself",
        shown(&directory)
    )
    .into())
}

fn update(repository: &Repository) -> Result<()> {
    if !repository.is_saved() {
        return Err(format!("{repository} is not saved; run `findex look {repository}`").into());
    }
    refuse_if_edited(repository)?;
    let directory = repository.directory()?;
    if git(&directory, &["branch", "--show-current"])?.is_empty() {
        let fixed = version(&directory)?;
        return Err(format!("{repository} is fixed at {fixed}; there is nothing to update").into());
    }
    eprintln!("Updating {repository}");
    git(
        &directory,
        &["fetch", "--quiet", "--depth", "1", "--no-tags", "origin"],
    )?;
    git(&directory, &["reset", "--quiet", "--hard", "@{upstream}"])?;
    Ok(())
}

/// Index the copy and write its map.
fn prepare(repository: &Repository) -> Result<()> {
    let directory = root(repository)?;
    eprintln!("Indexing");
    let stats = findex_index::synchronize(&directory)?;
    findex_index::embed(&directory)?;
    if stats.examined == 0 {
        eprintln!("No file in this repository could be indexed");
    }
    let commit = git(&directory, &["log", "-1", "--format=%h of %cs"])?;
    let version = version(&directory)?;
    let about = format!(
        "Source: https://github.com/{repository}, version `{version}`, commit {commit}. Copy: `{}`.",
        shown(&directory)
    );
    let mut map = findex_index::project_map(&directory, &repository.to_string(), &about)?;
    let request = findex_index::architecture::Request::default();
    let parts = findex_index::architecture::architecture(&directory, &request)?;
    if parts.source_files > 0 {
        map.push_str("\n#");
        map.push_str(&parts.render(2000));
    }
    std::fs::write(repository.map_file()?, map)?;
    Ok(())
}

fn present(repository: &Repository) -> Result<()> {
    let file = repository.map_file()?;
    if !file.is_file() {
        prepare(repository)?;
    }
    print!("{}", std::fs::read_to_string(&file)?);
    println!("\n---");
    println!("Map:     {}", shown(&file));
    println!("Source:  {}", shown(&repository.directory()?));
    println!("Ask:     findex look {repository} \"where is ... handled\"");
    println!(
        "         or paste an issue; agents with the Findex MCP server pass repo=\"{repository}\""
    );
    println!("Remove:  findex look --remove {repository}");
    Ok(())
}

/// Bytes in the files below a directory; links are not followed.
fn size(directory: &Path) -> u64 {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(found) if found.is_dir() => size(&entry.path()),
            Ok(found) if found.is_file() => found.len(),
            _ => 0,
        })
        .sum()
}

fn list() -> Result<()> {
    let saved = saved_repositories()?;
    if saved.is_empty() {
        println!("No saved repositories. {USAGE}");
    }
    for repository in saved {
        let directory = repository.directory()?;
        let commit = git(&directory, &["log", "-1", "--format=%h of %cs"]);
        let commit = commit.unwrap_or_else(|_| "unreadable copy".into());
        let version = version(&directory).unwrap_or_default();
        let index = storage_dir(&root(&repository)?)?;
        let megabytes = (size(&directory) + size(&index)) >> 20;
        println!(
            "{repository}  {version}  {commit}  {megabytes} MB  {}",
            shown(&directory)
        );
    }
    Ok(())
}

fn remove(repository: &Repository) -> Result<()> {
    let directory = repository.directory()?;
    if !repository.is_saved() {
        return Err(format!("{repository} is not saved").into());
    }
    refuse_if_edited(repository)?;
    let index = storage_dir(&root(repository)?)?;
    // A running Findex holds the index open: then the move fails before anything is lost.
    let doomed = index.with_extension("removed");
    discard(&doomed)?;
    if index.exists() {
        std::fs::rename(&index, &doomed).map_err(|err| {
            format!("{repository} is in use ({err}); close the sessions that asked about it")
        })?;
    }
    discard(&doomed)?;
    discard(&directory)?;
    let map = repository.map_file()?;
    if map.exists() {
        std::fs::remove_file(map)?;
    }
    println!("Removed {repository}: its copy, map and index");
    Ok(())
}
