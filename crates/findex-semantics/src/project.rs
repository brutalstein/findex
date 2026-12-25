//! Which file an import names: read from the project's own `tsconfig.json`, `package.json` and folders.

use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The files of a project. Paths are relative, with `/`.
pub trait Source {
    fn paths(&self) -> Vec<String>;
    fn read(&self, path: &str) -> Option<String>;
    /// What changes whenever a file does, such as its hash. `None`: not known.
    fn version(&self, _path: &str) -> Option<String> {
        None
    }
    /// Where a compiler's index says the name written at a place is defined, for exactly this version of both files.
    fn compiled(&self, _path: &str, _line: u32, _column: u32) -> Option<Vec<(String, u32)>> {
        None
    }
    /// Files that can hold a word, in a fixed order. A source without an index names all.
    fn containing(&self, _word: &str) -> Vec<String> {
        self.paths()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Module {
    File(String),
    /// A Python folder without `__init__.py`.
    Folder(String),
    /// Not part of this project.
    External,
    /// A path inside the project that names no file.
    Missing,
}

struct Paths {
    /// Folder of the configuration.
    dir: String,
    base: Option<String>,
    patterns: Vec<(String, Vec<String>)>,
}

struct Package {
    dir: String,
    data: Value,
}

pub struct Project {
    files: HashSet<String>,
    folders: HashSet<String>,
    configs: Vec<Paths>,
    packages: HashMap<String, Package>,
    by_dir: HashMap<String, String>,
    python_roots: Vec<String>,
    cache: RefCell<HashMap<(String, String, bool), Module>>,
}

const SCRIPT: [&str; 9] = [
    ".ts", ".tsx", ".mts", ".cts", ".d.ts", ".js", ".jsx", ".mjs", ".cjs",
];
const MAX_CONFIGS: usize = 400;

pub fn join(dir: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

pub fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// JSON with comments and trailing commas, as `tsconfig.json` allows.
pub fn relaxed_json(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                out.extend_from_slice(&bytes[start..i]);
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'}' | b']' => {
                while out.last().is_some_and(|b| b.is_ascii_whitespace()) {
                    out.pop();
                }
                if out.last() == Some(&b',') {
                    out.pop();
                }
                out.push(bytes[i]);
            }
            other => out.push(other),
        }
        i += 1;
    }
    serde_json::from_slice(&out).ok()
}

impl Project {
    pub fn new(source: &dyn Source) -> Self {
        let mut paths = source.paths();
        paths.sort();
        let mut folders = HashSet::new();
        for path in &paths {
            let mut dir = dir_of(path);
            while !dir.is_empty() && folders.insert(dir.to_owned()) {
                dir = dir_of(dir);
            }
        }
        let files: HashSet<String> = paths.iter().cloned().collect();
        let mut configs = Vec::new();
        let mut packages = HashMap::new();
        let mut members = HashSet::new();
        let mut by_dir = HashMap::new();
        let mut read = 0;
        for path in &paths {
            let name = path.rsplit('/').next().unwrap_or_default();
            let config = (name.starts_with("tsconfig") || name.starts_with("jsconfig"))
                && name.ends_with(".json");
            if !(config || name == "package.json")
                || read >= MAX_CONFIGS
                || path.contains("node_modules/")
            {
                continue;
            }
            read += 1;
            let Some(data) = source.read(path).and_then(|t| relaxed_json(&t)) else {
                continue;
            };
            let dir = dir_of(path).to_owned();
            if config {
                configs.extend(read_config(source, &dir, &data, 0));
                continue;
            }
            for list in ["dependencies", "devDependencies", "peerDependencies"] {
                let all = data.get(list).and_then(Value::as_object);
                let local = |v: &Value| v.as_str().is_some_and(|v| v.starts_with("workspace:"));
                let own = all.into_iter().flatten().filter(|(_, v)| local(v));
                members.extend(own.map(|(name, _)| name.clone()));
            }
            if let Some(name) = data.get("name").and_then(Value::as_str) {
                by_dir.insert(dir.clone(), name.to_owned());
                // A fixture may repeat a real package's name; the one nearest the root counts.
                let nearer = packages
                    .get(name)
                    .is_none_or(|p: &Package| depth(&dir) < depth(&p.dir));
                if nearer {
                    packages.insert(name.to_owned(), Package { dir, data });
                }
            }
        }
        // A package of this workspace whose own `package.json` is kept out of the index, by a `.gitignore` meant for built
        // ones for example. The only folder with its name and sources is taken for it.
        for name in members {
            if packages.contains_key(&name) {
                continue;
            }
            let last = name.rsplit('/').next().unwrap_or_default();
            let mut same = folders.iter().filter(|dir| {
                dir.rsplit('/').next() == Some(last)
                    && !by_dir.contains_key(*dir)
                    && folders.contains(&format!("{dir}/src"))
            });
            if let (Some(dir), None) = (same.next(), same.next()) {
                let (dir, data) = (dir.clone(), Value::Null);
                packages.insert(name, Package { dir, data });
            }
        }
        // The configuration nearest the importing file is asked first.
        configs.sort_by_key(|c| std::cmp::Reverse(c.dir.len()));
        let python_roots = ["", "src", "lib", "python"]
            .into_iter()
            .filter(|r| {
                r.is_empty() || folders.contains(*r) && !files.contains(&format!("{r}/__init__.py"))
            })
            .map(str::to_owned)
            .collect();
        Project {
            files,
            folders,
            configs,
            packages,
            by_dir,
            python_roots,
            cache: RefCell::default(),
        }
    }

    pub fn has(&self, path: &str) -> bool {
        self.files.contains(path)
    }

    /// `required`: read with `require`, which some packages answer with another file than `import`.
    pub fn resolve(&self, from: &str, module: &str, required: bool) -> Module {
        let key = (dir_of(from).to_owned(), module.to_owned(), required);
        if let Some(found) = self.cache.borrow().get(&key) {
            return found.clone();
        }
        let found = if from.ends_with(".py") || from.ends_with(".pyi") {
            self.python(from, module)
        } else {
            self.script(from, module, required)
        };
        self.cache.borrow_mut().insert(key, found.clone());
        found
    }

    fn script_file(&self, base: &str) -> Option<String> {
        if self.has(base) && SCRIPT.iter().any(|e| base.ends_with(e)) {
            // `x.js` beside `x.d.ts`: the declarations are what the compiler reads.
            return Some(base.to_owned());
        }
        for (written, real) in [
            (".js", [".ts", ".tsx", ".d.ts"]),
            (".jsx", [".tsx", ".ts", ".d.ts"]),
            (".mjs", [".mts", ".d.mts", ".ts"]),
            (".cjs", [".cts", ".d.cts", ".ts"]),
        ] {
            if let Some(stem) = base.strip_suffix(written) {
                if let Some(found) = real
                    .iter()
                    .map(|e| format!("{stem}{e}"))
                    .find(|p| self.has(p))
                {
                    return Some(found);
                }
            }
        }
        SCRIPT
            .iter()
            .map(|e| format!("{base}{e}"))
            .find(|p| self.has(p))
    }

    fn script_path(&self, required: bool, base: &str) -> Option<String> {
        if let Some(found) = self.script_file(base) {
            return Some(found);
        }
        if let Some(name) = self.by_dir.get(base) {
            if let Some(package) = self.packages.get(name).filter(|p| p.dir == base) {
                if let Some(found) = self.entry(required, package, "") {
                    return Some(found);
                }
            }
        }
        let index = if base.is_empty() {
            "index".to_owned()
        } else {
            format!("{base}/index")
        };
        self.script_file(&index)
    }

    fn script(&self, from: &str, module: &str, required: bool) -> Module {
        let dir = dir_of(from);
        if module.starts_with('.') {
            return match join(dir, module).and_then(|p| self.script_path(required, &p)) {
                Some(found) => Module::File(found),
                None => Module::Missing,
            };
        }
        for config in self
            .configs
            .iter()
            .filter(|c| c.dir.is_empty() || dir == c.dir || dir.starts_with(&format!("{}/", c.dir)))
        {
            let mut best: Option<(&str, &Vec<String>, &str)> = None;
            for (pattern, targets) in &config.patterns {
                let rest = match pattern.split_once('*') {
                    Some((before, after)) => module
                        .strip_prefix(before)
                        .and_then(|r| r.strip_suffix(after)),
                    None => (pattern == module).then_some(""),
                };
                if let Some(rest) = rest {
                    if best.is_none_or(|b| pattern.len() > b.0.len()) {
                        best = Some((pattern, targets, rest));
                    }
                }
            }
            if let Some((_, targets, rest)) = best {
                let base = config.base.as_deref().unwrap_or(&config.dir);
                for target in targets {
                    if let Some(found) = join(base, &target.replacen('*', rest, 1)).and_then(|p| {
                        self.script_path(required, &p)
                            .or_else(|| self.source_of_built(&p))
                    }) {
                        return Module::File(found);
                    }
                }
            }
            if let Some(base) = &config.base {
                if let Some(found) = join(base, module).and_then(|p| self.script_path(required, &p))
                {
                    return Module::File(found);
                }
            }
        }
        // `#x`: the nearest package's own imports.
        let mut at = dir;
        loop {
            if let Some(package) = self
                .by_dir
                .get(at)
                .and_then(|n| self.packages.get(n))
                .filter(|p| p.dir == at)
            {
                if module.starts_with('#') {
                    if let Some(found) = package
                        .data
                        .get("imports")
                        .and_then(|i| self.mapped(required, package, i, module))
                    {
                        return Module::File(found);
                    }
                    return Module::Missing;
                }
                break;
            }
            if at.is_empty() {
                break;
            }
            at = dir_of(at);
        }
        let cut = if module.starts_with('@') {
            module.match_indices('/').nth(1).map(|(i, _)| i)
        } else {
            module.find('/')
        };
        let (name, rest) = cut.map_or((module, ""), |i| (&module[..i], &module[i + 1..]));
        match self.packages.get(name) {
            Some(package) => self
                .entry(required, package, rest)
                .map_or(Module::External, Module::File),
            None => Module::External,
        }
    }

    /// A package's file for a subpath, from `exports`, `types`, `main` or the usual places.
    fn entry(&self, required: bool, package: &Package, rest: &str) -> Option<String> {
        let wanted = if rest.is_empty() {
            ".".to_owned()
        } else {
            format!("./{rest}")
        };
        if let Some(exports) = package.data.get("exports") {
            if let Some(found) = self.mapped(required, package, exports, &wanted) {
                return Some(found);
            }
        }
        if rest.is_empty() {
            for field in [
                "source",
                "types",
                "typings",
                if required { "main" } else { "module" },
                "main",
            ] {
                if let Some(found) = package
                    .data
                    .get(field)
                    .and_then(Value::as_str)
                    .and_then(|p| self.package_path(package, p))
                {
                    return Some(found);
                }
            }
            return [
                "src/index",
                "index",
                "source/index",
                "src/main",
                "lib/index",
            ]
            .iter()
            .find_map(|p| self.script_file(&join(&package.dir, p)?));
        }
        let direct = join(&package.dir, rest)?;
        self.script_path(required, &direct)
            .or_else(|| self.script_path(required, &join(&package.dir, &format!("src/{rest}"))?))
    }

    fn mapped(
        &self,
        required: bool,
        package: &Package,
        map: &Value,
        wanted: &str,
    ) -> Option<String> {
        let entries = match map {
            Value::Object(entries) if entries.keys().any(|k| k.starts_with(['.', '#'])) => entries,
            other if wanted == "." => return self.condition(required, package, other, ""),
            _ => return None,
        };
        if let Some(value) = entries.get(wanted) {
            return self.condition(required, package, value, "");
        }
        let mut best: Option<(&String, &Value, &str)> = None;
        for (pattern, value) in entries {
            let Some((before, after)) = pattern.split_once('*') else {
                continue;
            };
            if let Some(rest) = wanted
                .strip_prefix(before)
                .and_then(|r| r.strip_suffix(after))
            {
                if best.is_none_or(|b| pattern.len() > b.0.len()) {
                    best = Some((pattern, value, rest));
                }
            }
        }
        best.and_then(|(_, value, rest)| self.condition(required, package, value, rest))
    }

    fn condition(
        &self,
        required: bool,
        package: &Package,
        value: &Value,
        rest: &str,
    ) -> Option<String> {
        match value {
            Value::String(path) => self.package_path(package, &path.replace('*', rest)),
            Value::Array(all) => all
                .iter()
                .find_map(|v| self.condition(required, package, v, rest)),
            Value::Object(conditions) => [
                "source",
                "types",
                if required { "require" } else { "import" },
                "module",
                "default",
                "require",
                "node",
                "browser",
            ]
            .iter()
            .filter_map(|c| conditions.get(*c))
            .chain(conditions.values())
            .find_map(|v| self.condition(required, package, v, rest)),
            _ => None,
        }
    }

    fn package_path(&self, package: &Package, path: &str) -> Option<String> {
        let direct = join(&package.dir, path)?;
        // A folder's own package.json must not lead back here.
        self.script_file(&direct)
            .or_else(|| self.script_file(&format!("{direct}/index")))
            .or_else(|| self.source_of_built(&direct))
    }

    /// `packages/a/dist/esm/x.js` is built from `packages/a/src/x.ts`; the built file is not in the repository.
    fn source_of_built(&self, path: &str) -> Option<String> {
        let mut stem = path;
        for end in [
            ".d.ts", ".d.mts", ".d.cts", ".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".tsx",
        ] {
            if let Some(short) = path.strip_suffix(end) {
                stem = short;
                break;
            }
        }
        let parts: Vec<&str> = stem.split('/').collect();
        let built = parts.iter().rposition(|p| {
            matches!(
                *p,
                "dist" | "lib" | "build" | "out" | "es" | "esm" | "cjs" | "types" | "umd" | "dts"
            )
        })?;
        // The first of several (`dist/esm`) marks where the build folder starts.
        let mut first = built;
        while first > 0 && matches!(parts[first - 1], "dist" | "lib" | "build" | "out") {
            first -= 1;
        }
        let (before, after) = (parts[..first].join("/"), parts[built + 1..].join("/"));
        for source in ["src", "source", "lib", ""] {
            for name in [after.as_str(), "index"] {
                let candidate = join(&before, &format!("{source}/{name}"))?;
                if let Some(found) = self
                    .script_file(&candidate)
                    .or_else(|| self.script_file(&format!("{candidate}/index")))
                {
                    return Some(found);
                }
                if after.split('/').next_back() != before.split('/').next_back() && name != "index"
                {
                    continue;
                }
            }
        }
        None
    }

    pub fn python_at(&self, base: &str) -> Option<Module> {
        // Type checkers read a stub before the module it describes.
        for end in ["/__init__.pyi", "/__init__.py", ".pyi", ".py"] {
            let path = format!("{base}{end}");
            if self.has(&path) {
                return Some(Module::File(path));
            }
        }
        self.folders
            .contains(base)
            .then(|| Module::Folder(base.to_owned()))
    }

    fn python(&self, from: &str, module: &str) -> Module {
        let dots = module.chars().take_while(|c| *c == '.').count();
        let rest = module[dots..].trim().replace('.', "/");
        if dots > 0 {
            let mut dir = dir_of(from);
            for _ in 1..dots {
                dir = dir_of(dir);
            }
            let base = if rest.is_empty() {
                dir.to_owned()
            } else {
                join(dir, &rest).unwrap_or_default()
            };
            if rest.is_empty() {
                let own = if base.is_empty() {
                    "__init__.py".to_owned()
                } else {
                    format!("{base}/__init__.py")
                };
                return if self.has(&own) {
                    Module::File(own)
                } else {
                    Module::Folder(base)
                };
            }
            return self.python_at(&base).unwrap_or(Module::Missing);
        }
        let mut folder = None;
        // `json.py` means the library with `import json`; a package's own file can import from the package.
        let package = from.ends_with("/__init__.py") || from.ends_with("/__init__.pyi");
        let mut look = |root: &str| -> Option<Module> {
            let base = join(root, &rest)?;
            match self.python_at(&base) {
                Some(Module::File(found)) if package || found != from => Some(Module::File(found)),
                Some(Module::Folder(found)) => {
                    folder.get_or_insert(Module::Folder(found));
                    None
                }
                _ => None,
            }
        };
        for root in &self.python_roots {
            if let Some(found) = look(root) {
                return found;
            }
        }
        if !is_standard(module) {
            // A script finds the modules beside it; a nested project, those of its own root.
            let mut dir = dir_of(from);
            while !dir.is_empty() {
                if let Some(found) = look(dir).or_else(|| look(&format!("{dir}/src"))) {
                    return found;
                }
                dir = dir_of(dir);
            }
        } else {
            return Module::External;
        }
        folder.unwrap_or(Module::External)
    }
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.split('/').count()
    }
}

fn read_config(source: &dyn Source, dir: &str, data: &Value, level: u32) -> Option<Paths> {
    let options = data.get("compilerOptions");
    let base = options
        .and_then(|o| o.get("baseUrl"))
        .and_then(Value::as_str)
        .and_then(|b| join(dir, b));
    let patterns: Vec<(String, Vec<String>)> = options
        .and_then(|o| o.get("paths"))
        .and_then(Value::as_object)
        .map(|paths| {
            paths
                .iter()
                .map(|(k, v)| {
                    let targets = v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned);
                    (k.clone(), targets.collect())
                })
                .collect()
        })
        .unwrap_or_default();
    if base.is_some() || !patterns.is_empty() {
        return Some(Paths {
            dir: dir.to_owned(),
            base,
            patterns,
        });
    }
    if level > 6 {
        return None;
    }
    let parents = match data.get("extends") {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(all)) => all.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for parent in parents.into_iter().rev().filter(|p| p.starts_with('.')) {
        let path = join(dir, parent)?;
        let path = if path.ends_with(".json") {
            path
        } else {
            format!("{path}.json")
        };
        if let Some(data) = source.read(&path).and_then(|t| relaxed_json(&t)) {
            let from = dir_of(&path).to_owned();
            if let Some(found) = read_config(source, &from, &data, level + 1) {
                // Paths of a parent are relative to it, but hold for this folder.
                let base = found.base.or(Some(found.dir));
                return Some(Paths {
                    dir: dir.to_owned(),
                    base,
                    patterns: found.patterns,
                });
            }
        }
    }
    None
}

pub fn is_standard(module: &str) -> bool {
    const NAMES: &str = " __future__ _thread abc argparse array ast asyncio atexit base64 bdb binascii bisect builtins bz2 calendar cgi cmd code codecs collections colorsys compileall concurrent configparser contextlib contextvars copy copyreg csv ctypes curses dataclasses datetime dbm decimal difflib dis doctest email encodings enum errno faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac html http imaplib importlib inspect io ipaddress itertools json keyword linecache locale logging lzma mailbox marshal math mimetypes mmap multiprocessing netrc numbers operator optparse os pathlib pdb pickle pkgutil platform plistlib poplib posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc queue quopri random re readline reprlib resource runpy sched secrets select selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 ssl stat statistics string stringprep struct subprocess symtable sys sysconfig syslog tarfile telnetlib tempfile termios textwrap threading time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle types typing typing_extensions unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo ";
    let first = module.split('.').next().unwrap_or_default();
    !first.is_empty() && NAMES.contains(&format!(" {first} "))
}
