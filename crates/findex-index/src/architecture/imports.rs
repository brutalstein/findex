//! What a file says it needs: import statements of Python, TypeScript, JavaScript and Rust, read from the text alone.
//!
//! Comments and strings are skipped, so a sentence about an import is none. Nothing is guessed from names: a statement
//! names a file through the project's own settings, or it names nothing here.

use std::collections::{BTreeMap, HashMap, HashSet};

use findex_semantics::project::{dir_of, join, Module, Project};

/// A statement that names another module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Import {
    pub module: String,
    pub names: Vec<String>,
    pub line: u32,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Import,
    /// Passes the names on: `export … from`, `pub use`.
    Reexport,
    /// Needed by the type checker only.
    Type,
    /// Read when that line runs: `import(…)`, `require(…)`, or an import inside a function.
    Late,
}

/// Where an import leads.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Target {
    File(String),
    /// A package from elsewhere, by the name it is installed under.
    Package(String),
    /// Looks like a module of this project, and none was found.
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token<'a> {
    Word(&'a str),
    Text(&'a str),
    Mark(u8),
}

/// The length of a character that starts with `byte`.
fn width(byte: u8) -> usize {
    match byte {
        0xf0.. => 4,
        0xe0.. => 3,
        0xc0.. => 2,
        _ => 1,
    }
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Words, strings and marks of a script with their lines.
fn script_tokens(text: &str) -> Vec<(Token<'_>, u32)> {
    let bytes = text.as_bytes();
    let (mut out, mut i, mut line) = (Vec::new(), 0, 1);
    // Open braces inside each `${` of a template.
    let mut templates: Vec<usize> = Vec::new();
    let mut inside = false;
    while i < bytes.len() {
        let b = bytes[i];
        if inside {
            match b {
                b'\\' => i += 1,
                b'`' => inside = false,
                b'$' if bytes.get(i + 1) == Some(&b'{') => {
                    templates.push(0);
                    inside = false;
                    i += 1;
                }
                b'\n' => line += 1,
                _ => {}
            }
            i += 1;
            continue;
        }
        match b {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                    line += u32::from(bytes[i] == b'\n');
                    i += 1;
                }
                i += 2;
            }
            b'\'' | b'"' => {
                let (start, begun) = (i + 1, line);
                i += 1;
                while i < bytes.len() && bytes[i] != b && bytes[i] != b'\n' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                let end = i.min(bytes.len());
                // An apostrophe in a pattern or in markup closes with its line.
                if bytes.get(i) == Some(&b) {
                    i += 1;
                }
                out.push((Token::Text(text.get(start..end).unwrap_or_default()), begun));
            }
            b'`' => {
                inside = true;
                i += 1;
            }
            _ if word_byte(b) => {
                let start = i;
                while i < bytes.len() && word_byte(bytes[i]) {
                    i += 1;
                }
                out.push((Token::Word(&text[start..i]), line));
            }
            _ => {
                if let Some(open) = templates.last_mut() {
                    match b {
                        b'{' => *open += 1,
                        b'}' if *open == 0 => {
                            templates.pop();
                            inside = true;
                        }
                        b'}' => *open -= 1,
                        _ => {}
                    }
                }
                if !b.is_ascii_whitespace() {
                    out.push((Token::Mark(b), line));
                }
                i += 1;
            }
        }
    }
    out
}

/// The code between the `<script>` tags of a component file, with the lines before it kept.
fn scripts_of(text: &str) -> String {
    let (mut out, mut code) = (String::with_capacity(text.len()), false);
    for line in text.lines() {
        let tag = line.trim_start();
        if tag.starts_with("</script") {
            code = false;
        }
        if code {
            out.push_str(line);
        }
        if tag.starts_with("<script") && !line.contains("</script") {
            code = true;
        }
        out.push('\n');
    }
    out
}

pub(super) fn script(path: &str, text: &str) -> Vec<Import> {
    let cut;
    let text = if [".vue", ".svelte", ".astro"]
        .iter()
        .any(|e| path.ends_with(e))
    {
        cut = scripts_of(text);
        &cut
    } else {
        text
    };
    let tokens = script_tokens(text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let (token, line) = tokens[i];
        let before = i.checked_sub(1).map(|p| tokens[p].0);
        i += 1;
        let Token::Word(word) = token else { continue };
        if !matches!(word, "import" | "export" | "require") || before == Some(Token::Mark(b'.')) {
            continue;
        }
        let called = tokens.get(i).map(|t| t.0) == Some(Token::Mark(b'('));
        if called || word == "require" {
            if let (true, Some((Token::Text(module), _))) =
                (called && word != "export", tokens.get(i + 1))
            {
                if let Some((Token::Mark(b')' | b','), _)) = tokens.get(i + 2) {
                    out.push(Import {
                        module: (*module).to_owned(),
                        names: Vec::new(),
                        line,
                        kind: Kind::Late,
                    });
                }
            }
            continue;
        }
        let mut names = Vec::new();
        let mut kind = if word == "export" {
            Kind::Reexport
        } else {
            Kind::Import
        };
        let mut braces = 0;
        for (at, (token, _)) in tokens[i..].iter().enumerate().take(4_000) {
            match token {
                Token::Text(module) => {
                    let from = at > 0 && tokens[i + at - 1].0 == Token::Word("from");
                    if from || at == 0 && word == "import" {
                        i += at + 1;
                        out.push(Import {
                            module: (*module).to_owned(),
                            names: std::mem::take(&mut names),
                            line,
                            kind,
                        });
                    }
                    break;
                }
                Token::Word("type") if at == 0 => kind = Kind::Type,
                Token::Word("from" | "as" | "type") => {}
                // `import a from`, `export * from`: anything else is a declaration.
                Token::Word(
                    "const" | "let" | "var" | "function" | "class" | "default" | "interface"
                    | "enum" | "async" | "abstract" | "declare" | "namespace",
                ) if braces == 0 => break,
                Token::Word(name) => names.push((*name).to_owned()),
                Token::Mark(b'{') => braces += 1,
                Token::Mark(b'}') => braces -= 1,
                Token::Mark(b'*' | b',') => {}
                Token::Mark(_) => break,
            }
        }
    }
    out
}

/// Statements of a Python file that begin with `import` or `from`, on one line each.
fn python_statements(text: &str) -> Vec<(String, u32, bool)> {
    let bytes = text.as_bytes();
    let (mut out, mut i, mut line) = (Vec::new(), 0, 1);
    let (mut current, mut begun, mut depth, mut indent) = (String::new(), 1, 0_i32, 0);
    let mut fresh = true;
    while i <= bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(b'\n');
        match b {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'\'' | b'"' => {
                let long = bytes.get(i + 1) == Some(&b) && bytes.get(i + 2) == Some(&b);
                i += if long { 3 } else { 1 };
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        line += u32::from(bytes.get(i + 1) == Some(&b'\n'));
                        i += 2;
                        continue;
                    }
                    if long && bytes[i..].starts_with(&[b, b, b]) {
                        i += 3;
                        break;
                    }
                    if !long && (bytes[i] == b || bytes[i] == b'\n') {
                        i += usize::from(bytes[i] == b);
                        break;
                    }
                    line += u32::from(bytes[i] == b'\n');
                    i += 1;
                }
                current.push('"');
                fresh = false;
                continue;
            }
            b'\\' if matches!(bytes.get(i + 1), Some(b'\n' | b'\r')) => {
                i += 1 + usize::from(bytes.get(i + 1) == Some(&b'\r'));
                current.push(' ');
                line += 1;
            }
            b'\n' | b';' if depth <= 0 || b == b'\n' && !current.contains("import") => {
                let statement = current.trim();
                if statement.starts_with("import ") || statement.starts_with("from ") {
                    out.push((statement.to_owned(), begun, indent > 0));
                }
                current.clear();
                line += u32::from(b == b'\n');
                begun = line;
                depth = depth.max(0);
                fresh = b == b'\n';
                indent = if fresh { 0 } else { indent };
            }
            b'\n' => {
                current.push(' ');
                line += 1;
            }
            b' ' | b'\t' if fresh => indent += 1,
            _ => {
                fresh = false;
                depth += i32::from(matches!(b, b'(' | b'[' | b'{'));
                depth -= i32::from(matches!(b, b')' | b']' | b'}'));
                let end = (i + width(b)).min(text.len());
                current.push_str(text.get(i..end).unwrap_or_default());
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

pub(super) fn python(text: &str) -> Vec<Import> {
    let mut out = Vec::new();
    for (statement, line, inner) in python_statements(text) {
        let kind = if inner { Kind::Late } else { Kind::Import };
        let bare = |part: &str| part.split(" as ").next().unwrap_or(part).trim().to_owned();
        if let Some(modules) = statement.strip_prefix("import ") {
            for module in modules.split(',').map(bare).filter(|m| !m.is_empty()) {
                out.push(Import {
                    module,
                    names: Vec::new(),
                    line,
                    kind,
                });
            }
        } else if let Some((module, names)) = statement.strip_prefix("from ").and_then(|rest| {
            rest.split_once(" import")
                .or_else(|| rest.split_once(".import"))
        }) {
            let names = names.trim().trim_start_matches('(').trim_end_matches(')');
            let names = names.split(',').map(bare).filter(|n| !n.is_empty());
            out.push(Import {
                module: module.replace(' ', ""),
                names: names.collect(),
                line,
                kind,
            });
        }
    }
    out
}

/// Words and marks of a Rust file, without comments, strings and lifetimes.
fn rust_tokens(text: &str) -> Vec<(Token<'_>, u32)> {
    let bytes = text.as_bytes();
    let (mut out, mut i, mut line) = (Vec::new(), 0, 1);
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes[i..].starts_with(b"/*") {
                        depth += 1;
                        i += 1;
                    } else if bytes[i..].starts_with(b"*/") {
                        depth -= 1;
                        i += 1;
                    }
                    line += u32::from(bytes.get(i) == Some(&b'\n'));
                    i += 1;
                }
            }
            b'r' if matches!(bytes.get(i + 1), Some(b'"' | b'#')) => {
                let marks = bytes[i + 1..].iter().take_while(|c| **c == b'#').count();
                if bytes.get(i + 1 + marks) != Some(&b'"') {
                    i += 1 + marks; // `r#type`
                    continue;
                }
                let end = format!("\"{}", "#".repeat(marks));
                let start = i + 2 + marks;
                let length = text.get(start..).and_then(|rest| rest.find(&end));
                let stop = length.map_or(bytes.len(), |n| start + n + end.len());
                line += bytes[i..stop].iter().filter(|c| **c == b'\n').count() as u32;
                i = stop;
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    let skip = if bytes[i] == b'\\' { 2 } else { 1 };
                    for c in bytes[i..].iter().take(skip) {
                        line += u32::from(*c == b'\n');
                    }
                    i += skip;
                }
                i += 1;
            }
            b'\'' => {
                // `'a'` and `'\n'` are characters, `'a` is a lifetime.
                let next = bytes.get(i + 1).copied().unwrap_or(b' ');
                if next == b'\\' {
                    i += 3;
                    while i < bytes.len() && bytes[i] != b'\'' && bytes[i] != b'\n' {
                        i += 1;
                    }
                    i += 1;
                } else {
                    let after = i + 1 + width(next);
                    let closed = bytes.get(after) == Some(&b'\'');
                    i = if closed { after + 1 } else { i + 1 };
                }
            }
            _ if word_byte(b) => {
                let start = i;
                while i < bytes.len() && word_byte(bytes[i]) {
                    i += 1;
                }
                out.push((Token::Word(&text[start..i]), line));
            }
            _ => {
                if !b.is_ascii_whitespace() {
                    out.push((Token::Mark(b), line));
                }
                i += 1;
            }
        }
    }
    out
}

/// Every path in `a::{b, c::d as e, *}`, starting at `at`; returns where the tree ends.
fn use_tree(
    tokens: &[(Token<'_>, u32)],
    mut at: usize,
    head: &[String],
    out: &mut Vec<(Vec<String>, u32)>,
    depth: usize,
) -> usize {
    let mut path = head.to_vec();
    let mut line = tokens.get(at).map_or(0, |t| t.1);
    let mut done = false;
    while let Some((token, here)) = tokens.get(at) {
        match token {
            Token::Word("as") => {
                at += 2;
                continue;
            }
            Token::Word("self") if !path.is_empty() => {}
            Token::Word(word) => {
                path.push((*word).to_owned());
                line = *here;
            }
            Token::Mark(b':') => {}
            Token::Mark(b'*') => {}
            Token::Mark(b'{') if depth < 12 => {
                at += 1;
                loop {
                    at = use_tree(tokens, at, &path, out, depth + 1);
                    match tokens.get(at).map(|t| t.0) {
                        Some(Token::Mark(b',')) => at += 1,
                        _ => break,
                    }
                    if tokens.get(at).map(|t| t.0) == Some(Token::Mark(b'}')) {
                        break;
                    }
                }
                at += 1;
                done = true;
                break;
            }
            _ => break,
        }
        at += 1;
    }
    if !done && path.len() > head.len().min(1) {
        out.push((path, line));
    }
    at
}

/// Rust paths a file writes: `use` trees, and `crate::…`, `super::…` or a workspace crate's path in the code.
pub(super) fn rust(text: &str, crates: &HashSet<String>) -> Vec<Import> {
    let tokens = rust_tokens(text);
    let mut out: Vec<Import> = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0;
    // Braces that `mod name {` opened: `super` inside means this file.
    let (mut depth, mut inner) = (0_usize, Vec::new());
    while i < tokens.len() {
        let (token, _) = tokens[i];
        let word = match token {
            Token::Mark(b'{') => {
                depth += 1;
                i += 1;
                continue;
            }
            Token::Mark(b'}') => {
                depth = depth.saturating_sub(1);
                if inner.last() == Some(&depth) {
                    inner.pop();
                }
                i += 1;
                continue;
            }
            Token::Word(word) => word,
            _ => {
                i += 1;
                continue;
            }
        };
        let colon = |at: usize| tokens.get(at).map(|t| t.0) == Some(Token::Mark(b':'));
        if word == "mod" && tokens.get(i + 2).map(|t| t.0) == Some(Token::Mark(b'{')) {
            inner.push(depth);
            i += 2;
            continue;
        }
        let mut paths = Vec::new();
        let mut kind = Kind::Import;
        if word == "use" {
            let public = i.checked_sub(1).map(|p| tokens[p].0);
            if matches!(public, Some(Token::Word("pub") | Token::Mark(b')'))) {
                kind = Kind::Reexport;
            }
            let start = i + 1 + if colon(i + 1) { 2 } else { 0 };
            i = use_tree(&tokens, start, &[], &mut paths, 0).max(i + 1);
        } else if (matches!(word, "crate" | "super") || crates.contains(word))
            && colon(i + 1)
            && colon(i + 2)
            && !(i > 0 && colon(i - 1))
        {
            let mut path = vec![word.to_owned()];
            let line = tokens[i].1;
            i += 1;
            while colon(i) && colon(i + 1) {
                let Some((Token::Word(next), _)) = tokens.get(i + 2) else {
                    break;
                };
                path.push((*next).to_owned());
                i += 3;
            }
            paths.push((path, line));
        } else {
            i += 1;
            continue;
        }
        for (mut path, line) in paths {
            // Leave the modules written out in this file.
            let mut levels = inner.len();
            while levels > 0 && path.first().is_some_and(|p| p == "super") {
                path.remove(0);
                levels -= 1;
            }
            let own = path.first().is_none_or(|p| p == "self") || levels < inner.len();
            if own && path.first().is_none_or(|p| p != "super") {
                path.insert(0, "self".to_owned());
            }
            let module = path.join("::");
            if seen.insert(module.clone()) {
                let names = path.last().cloned().into_iter().collect();
                out.push(Import {
                    module,
                    names,
                    line,
                    kind,
                });
            }
        }
    }
    out
}

/// A line-by-line reading of the tables in a TOML manifest: enough for names, paths and lists.
pub(super) fn toml(text: &str) -> Vec<(String, String, String)> {
    let (mut section, mut out) = (String::new(), Vec::new());
    let mut open: Option<(String, String)> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some((key, mut value)) = open.take() {
            if !line.starts_with('#') {
                value.push(' ');
                value.push_str(line);
            }
            if line.contains(']') {
                out.push((section.clone(), key, value));
            } else {
                open = Some((key, value));
            }
        } else if line.starts_with('[') {
            let name = line.split('#').next().unwrap_or(line);
            section = name.trim().trim_matches(['[', ']']).replace('"', "");
        } else if let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) {
            let (key, value) = (key.trim().trim_matches('"').to_owned(), value.trim());
            if value.starts_with('[') && !value.contains(']') {
                open = Some((key, value.to_owned()));
            } else {
                out.push((section.clone(), key, value.to_owned()));
            }
        }
    }
    out
}

/// Texts between quotes.
pub(super) fn quoted(value: &str) -> Vec<String> {
    let mark = if value.contains('"') { '"' } else { '\'' };
    let parts = value.split(mark).skip(1).step_by(2);
    parts.map(str::to_owned).collect()
}

struct Crate {
    /// Folder whose files are the crate's top modules, and the file that declares them.
    source: String,
    root: String,
}

/// Rust crates of the project: which file a path such as `crate::a::B` means.
pub(super) struct Crates {
    all: Vec<Crate>,
    pub names: HashSet<String>,
    by_name: HashMap<String, usize>,
}

impl Crates {
    pub fn new(manifests: &BTreeMap<String, String>, has: &dyn Fn(&str) -> bool) -> Self {
        let (mut all, mut by_name) = (Vec::new(), HashMap::new());
        for (path, text) in manifests {
            if !path.ends_with("Cargo.toml") {
                continue;
            }
            let dir = dir_of(path);
            let at = |rest: &str| join(dir, rest).unwrap_or_default();
            let (mut name, mut root, mut package) = (None, None, None);
            for (section, key, value) in toml(text) {
                let text = quoted(&value).into_iter().next();
                match (section.as_str(), key.as_str()) {
                    ("package", "name") => package = text,
                    ("lib", "name") => name = text,
                    ("lib", "path") => root = text.map(|t| at(&t)),
                    _ => {}
                }
            }
            let Some(name) = name.or_else(|| package.clone()) else {
                continue;
            };
            let root = root.or_else(|| {
                let usual = [at("src/lib.rs"), at("src/main.rs")];
                usual.into_iter().find(|p| has(p))
            });
            if let Some(root) = root {
                // Bindings often call their library as the crate they wrap; `use` means the crate.
                let first = package.as_ref() == Some(&name);
                let name = name.replace('-', "_");
                if first || !by_name.contains_key(&name) {
                    by_name.insert(name, all.len());
                }
                all.push(Crate {
                    source: dir_of(&root).to_owned(),
                    root,
                });
            }
        }
        Self {
            all,
            names: by_name.keys().cloned().collect(),
            by_name,
        }
    }

    /// The crate a file belongs to and its module path in it.
    fn home(&self, path: &str) -> Option<(&Crate, Vec<String>)> {
        let inside = |c: &&Crate| {
            c.source.is_empty()
                || path.starts_with(&c.source) && path[c.source.len()..].starts_with('/')
        };
        let home = self
            .all
            .iter()
            .filter(inside)
            .max_by_key(|c| c.source.len())?;
        let rest = path[home.source.len()..].trim_start_matches('/');
        let mut parts: Vec<String> = rest.split('/').map(str::to_owned).collect();
        let file = parts.pop()?;
        let stem = file.trim_end_matches(".rs");
        if parts.first().is_some_and(|p| p == "bin") {
            return None;
        }
        if stem != "mod"
            && path != home.root
            && !(parts.is_empty() && matches!(stem, "lib" | "main"))
        {
            parts.push(stem.to_owned());
        }
        Some((home, parts))
    }

    /// The file of the deepest module that a path goes through.
    fn walk(home: &Crate, path: &[String], has: &dyn Fn(&str) -> bool) -> (String, usize) {
        let mut found = (home.root.clone(), 0);
        for length in 1..=path.len() {
            let base = path[..length].join("/");
            let base = join(&home.source, &base).unwrap_or_default();
            let file = [format!("{base}.rs"), format!("{base}/mod.rs")];
            match file.into_iter().find(|p| has(p)) {
                Some(file) => found = (file, length),
                None => break,
            }
        }
        found
    }

    pub fn resolve(&self, from: &str, module: &str, has: &dyn Fn(&str) -> bool) -> Option<Target> {
        let mut path: Vec<String> = module.split("::").map(str::to_owned).collect();
        let first = path.first()?.clone();
        let own = matches!(first.as_str(), "crate" | "self" | "super");
        if !own {
            let Some(index) = self.by_name.get(&first) else {
                // A module declared next to this one, or a package.
                if let Some((home, here)) = self.home(from) {
                    let mut near = here;
                    near.push(first.clone());
                    let wanted = near.len();
                    let (_, length) = Self::walk(home, &near, has);
                    if length == wanted {
                        near.extend(path.drain(1..));
                        return Some(Target::File(Self::walk(home, &near, has).0));
                    }
                }
                let library = matches!(
                    first.as_str(),
                    "std" | "core" | "alloc" | "proc_macro" | "test"
                );
                let name = first.starts_with(|c: char| c.is_ascii_lowercase()) && !library;
                return name.then_some(Target::Package(first));
            };
            path.remove(0);
            return Some(Target::File(Self::walk(&self.all[*index], &path, has).0));
        }
        let (home, here) = self.home(from)?;
        let mut whole = if first == "crate" { Vec::new() } else { here };
        for part in path {
            match part.as_str() {
                "crate" | "self" => {}
                "super" => {
                    whole.pop();
                }
                _ => whole.push(part),
            }
        }
        Some(Target::File(Self::walk(home, &whole, has).0))
    }
}

/// Files that an import of a script or a Python module leads to, each with the names it takes from there.
pub(super) fn targets(
    project: &Project,
    from: &str,
    import: &Import,
) -> Vec<(Target, Vec<String>)> {
    let python = from.ends_with(".py") || from.ends_with(".pyi");
    let module = import.module.as_str();
    if !python {
        let required = import.kind == Kind::Late;
        let bare = module.split(['?', '#']).next().unwrap_or(module);
        let bare = if bare.is_empty() { module } else { bare };
        let target = match project.resolve(from, bare, required) {
            Module::File(file) => Target::File(file),
            Module::Folder(_) => Target::Missing,
            Module::External => {
                // `@scope/name/part` and `name/part` are installed as `@scope/name` and `name`.
                let count = if bare.starts_with('@') { 2 } else { 1 };
                let name: Vec<&str> = bare.splitn(count + 1, '/').take(count).collect();
                let name = name.join("/");
                Target::Package(name.trim_start_matches("node:").to_owned())
            }
            Module::Missing => {
                let near = join(dir_of(from), bare).filter(|_| bare.starts_with('.'));
                // A bundler finds a component by its bare name; a compiler does not.
                let ends = ["", ".vue", ".svelte", "/index.vue"];
                let near = near.and_then(|p| {
                    ends.iter()
                        .map(|e| format!("{p}{e}"))
                        .find(|p| project.has(p))
                });
                near.map_or(Target::Missing, Target::File)
            }
        };
        return vec![(target, import.names.clone())];
    }
    let top = || module.split('.').next().unwrap_or(module).to_owned();
    let whole = match project.resolve(from, module, false) {
        Module::File(file) => Some(file),
        Module::External => return vec![(Target::Package(top()), import.names.clone())],
        Module::Missing => return vec![(Target::Missing, import.names.clone())],
        Module::Folder(_) => None,
    };
    // `from package import module` names a file of its own.
    let (mut out, mut rest) = (Vec::new(), Vec::new());
    for name in &import.names {
        let dot = if module.ends_with('.') { "" } else { "." };
        let package = whole
            .as_ref()
            .is_none_or(|f| f.ends_with("__init__.py") || f.ends_with("__init__.pyi"));
        let part = package.then(|| project.resolve(from, &format!("{module}{dot}{name}"), false));
        match part {
            Some(Module::File(file)) if Some(&file) != whole.as_ref() => {
                out.push((Target::File(file), vec![name.clone()]));
            }
            _ => rest.push(name.clone()),
        }
    }
    match whole {
        Some(file) if !rest.is_empty() || import.names.is_empty() => {
            out.push((Target::File(file), rest));
        }
        None if !rest.is_empty() => out.push((Target::Missing, rest)),
        _ => {}
    }
    out
}
