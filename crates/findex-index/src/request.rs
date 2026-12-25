//! What a request is about, without the words that only address the reader.
//!
//! Agents and people wrap a subject in instructions: `Find the code responsible for X. I need
//! to modify it, so list the most relevant files first.` Those words occur all over source
//! code and would outvote the subject. A bare question or name is returned unchanged.

/// Someone is speaking to the reader.
const PERSON: &[&str] = &[
    "i", "me", "my", "we", "us", "our", "let", "please", "lütfen", "bana", "bul", "göster",
    "hangi", "nerede", "açıkla", "incele", "düzelt", "listele",
];

/// Starts an instruction when it opens a clause.
const IMPERATIVE: &[&str] = &[
    "analyze",
    "debug",
    "describe",
    "explain",
    "explore",
    "find",
    "fix",
    "give",
    "help",
    "identify",
    "inspect",
    "investigate",
    "list",
    "locate",
    "look",
    "open",
    "point",
    "review",
    "search",
    "show",
    "task",
    "tell",
    "trace",
    "understand",
];

/// About the work, not about the program.
const REQUEST: &[&str] = &[
    "analyze",
    "before",
    "broken",
    "bug",
    "bugs",
    "buggy",
    "change",
    "changes",
    "changing",
    "code",
    "codebase",
    "correct",
    "debug",
    "describe",
    "determine",
    "edit",
    "exact",
    "exactly",
    "explain",
    "explore",
    "extend",
    "failing",
    "file",
    "files",
    "find",
    "fix",
    "fixing",
    "give",
    "help",
    "identify",
    "implement",
    "implementation",
    "implemented",
    "implementing",
    "improve",
    "including",
    "inspect",
    "investigate",
    "let",
    "locate",
    "look",
    "looking",
    "making",
    "me",
    "modify",
    "modifying",
    "most",
    "my",
    "need",
    "our",
    "please",
    "problem",
    "project",
    "refactor",
    "refactoring",
    "related",
    "relevant",
    "repo",
    "repository",
    "responsible",
    "should",
    "show",
    "task",
    "tell",
    "touch",
    "understand",
    "understanding",
    "us",
    "want",
    "we",
    "would",
    "açıkla",
    "bana",
    "bir",
    "bu",
    "bul",
    "bulmam",
    "değiştireceğim",
    "değiştirmek",
    "değiştirmem",
    "dosya",
    "dosyada",
    "dosyalar",
    "dosyaları",
    "dosyası",
    "dosyasını",
    "dosyayı",
    "düzelt",
    "düzelteceğim",
    "düzeltmem",
    "fonksiyon",
    "gerek",
    "gerekiyor",
    "göster",
    "hangi",
    "ile",
    "ilgili",
    "incele",
    "inceliyorum",
    "istiyorum",
    "için",
    "kod",
    "kodu",
    "kodunu",
    "kodda",
    "lazım",
    "listele",
    "lütfen",
    "nasıl",
    "nerede",
    "olan",
    "sonra",
    "ve",
    "yapan",
    "yer",
];

/// About the program in one sentence and about the work in the next. Dropped only from a
/// clause that says nothing else: `Locate the entry point and the core logic.`
const EITHER: &[&str] = &[
    "add",
    "adding",
    "affected",
    "after",
    "anything",
    "area",
    "ask",
    "behavior",
    "break",
    "breaks",
    "call",
    "cause",
    "check",
    "class",
    "classes",
    "context",
    "core",
    "definition",
    "depend",
    "depends",
    "directory",
    "else",
    "entry",
    "everything",
    "expected",
    "first",
    "fit",
    "function",
    "functions",
    "here",
    "issue",
    "issues",
    "know",
    "line",
    "lines",
    "list",
    "live",
    "lives",
    "logic",
    "main",
    "make",
    "method",
    "methods",
    "might",
    "module",
    "modules",
    "open",
    "part",
    "patch",
    "place",
    "point",
    "production",
    "propose",
    "read",
    "reading",
    "report",
    "reported",
    "request",
    "review",
    "right",
    "root",
    "search",
    "see",
    "so",
    "source",
    "start",
    "ticket",
    "together",
    "trace",
    "update",
    "user",
    "users",
    "verify",
    "where",
    "work",
    "working",
    "works",
    "write",
    "hata",
    "kaynak",
    "özellik",
    "özelliği",
    "şu",
];

/// Joins words; carries nothing when it is left at the edge of a clause.
const JOINING: &[&str] = &[
    "a", "about", "all", "an", "and", "any", "are", "as", "at", "be", "by", "can", "could", "do",
    "does", "for", "from", "has", "have", "how", "i", "if", "in", "into", "is", "it", "its", "not",
    "of", "on", "or", "that", "the", "their", "them", "then", "there", "they", "this", "to",
    "used", "was", "what", "when", "where", "which", "who", "why", "will", "with", "you", "your",
];

/// The word a token stands for, in lower case and without punctuation or a suffix after an
/// apostrophe. Empty for anything written as code, which is always part of the subject.
fn plain(token: &str) -> String {
    let word = token.trim_matches(|c: char| !c.is_alphanumeric() && c != '`' && c != '_');
    let word = word.split(['\'', '’']).next().unwrap_or(word);
    let inner_capital = word.chars().skip(1).any(char::is_uppercase);
    if inner_capital || !word.chars().all(char::is_alphabetic) {
        return String::new();
    }
    word.to_lowercase()
}

fn is(set: &[&str], word: &str) -> bool {
    set.contains(&word)
}

/// Kinds of code that a keyword search lists after its subject.
const KINDS: &[&str] = &[
    "class",
    "code",
    "definition",
    "file",
    "files",
    "function",
    "functions",
    "implementation",
    "method",
    "module",
    "source",
];

type Word<'a> = (&'a str, String);

fn clauses(task: &str) -> Vec<Vec<Word<'_>>> {
    let mut clauses = vec![Vec::new()];
    for line in task.lines() {
        for token in line.split_whitespace() {
            if let Some(clause) = clauses.last_mut() {
                clause.push((token, plain(token)));
            }
            if token.ends_with(['.', ',', ';', ':', '?', '!']) || matches!(token, "-" | "–" | "—")
            {
                clauses.push(Vec::new());
            }
        }
        clauses.push(Vec::new());
    }
    clauses
}

/// A clause without its instruction words, and without what they leave dangling at its ends.
fn said<'a>(clause: &'a [Word<'a>]) -> &'a [Word<'a>] {
    let empty = |word: &str| is(REQUEST, word) || is(JOINING, word);
    let mut from = 0;
    while let Some((_, word)) = clause.get(from) {
        // `Search the codebase for X`, but not `search index`.
        let instruction =
            is(IMPERATIVE, word) && clause.get(from + 1).is_some_and(|(_, next)| empty(next));
        if !empty(word) && !instruction {
            break;
        }
        from += 1;
    }
    let rest = &clause[from..];
    let kinds = |(_, word): &&Word| is(KINDS, word);
    let listed = rest.iter().rev().take_while(kinds).count();
    let rest = &rest[..rest.len() - if listed > 1 { listed } else { 0 }];
    let dangling = |(_, word): &&Word| empty(word);
    &rest[..rest.len() - rest.iter().rev().take_while(dangling).count()]
}

/// Has a word that belongs to the program rather than to the request.
fn has_content(clause: &[Word]) -> bool {
    clause.iter().any(|(token, word)| {
        let word = word.as_str();
        token.contains(char::is_alphanumeric)
            && ![REQUEST, JOINING, EITHER].iter().any(|set| is(set, word))
    })
}

/// The clauses of `task` that mention the program, whole; all of it when none does.
pub(crate) fn clauses_about_code(task: &str) -> String {
    let clauses = clauses(task);
    let about = clauses.iter().filter(|clause| has_content(clause));
    let tokens: Vec<&str> = about.flatten().map(|(token, _)| *token).collect();
    if tokens.is_empty() {
        return task.to_owned();
    }
    tokens.join(" ")
}

/// The part of `task` that names what to look for. Never empty when `task` is not.
pub(crate) fn subject(task: &str) -> String {
    let clauses = clauses(task);
    let words = || clauses.iter().flatten().map(|(_, word)| word.as_str());
    let kinds = |clause: &Vec<Word>| {
        let listed = clause.iter().rev().take_while(|(_, word)| is(KINDS, word));
        listed.count() > 1
    };
    let addressed = words().any(|word| is(PERSON, word))
        || words().filter(|word| is(REQUEST, word)).count() > 2
        || clauses
            .iter()
            .any(|c| c.len() > 1 && is(IMPERATIVE, &c[0].1) || kinds(c));
    if !addressed {
        return task.to_owned();
    }
    let about = clauses.iter().filter(|clause| has_content(clause));
    let mut kept: Vec<&[Word]> = about.map(|clause| said(clause)).collect();
    if kept.is_empty() {
        // `Show me the entry point.`: the first thing said is the subject after all.
        let first = clauses.iter().map(|clause| said(clause));
        kept.extend(first.filter(|said| !said.is_empty()).take(1));
    }
    let tokens: Vec<&str> = kept
        .iter()
        .flat_map(|said| said.iter())
        .filter(|(_, word)| !is(REQUEST, word))
        .map(|(token, _)| *token)
        .collect();
    let subject = tokens.join(" ");
    let subject = subject.trim_end_matches(['.', ',', ';', ':', '?', '!']);
    if subject.is_empty() { task } else { subject }.to_owned()
}

#[cfg(test)]
mod tests {
    use super::subject;

    #[test]
    fn instructions_around_a_subject_are_dropped() {
        for (task, expected) in [
            ("Find the code responsible for request routing. I need to modify it, so list the most relevant files first.", "request routing"),
            ("Find Router", "Router"),
            ("Search the codebase for Axios and show me where it is implemented, including anything that might break.", "Axios"),
            ("path parameters type conversion implementation function class file", "path parameters type conversion"),
            ("Show me the search index", "search index"),
            ("Task: retry backoff\nContext: the user reported that this does not work as expected. Locate the entry point and the core logic.", "retry backoff"),
            ("I'm fixing a bug in `parse_url`. Which files should I read?", "`parse_url`"),
            ("oturum yenileme ile ilgili kodu bul, hangi dosyayı değiştirmem gerekiyor?", "oturum yenileme"),
        ] {
            assert_eq!(subject(task), expected);
        }
    }

    #[test]
    fn plain_questions_and_names_are_untouched() {
        for task in [
            "file upload handling",
            "how list push and pop operations are implemented",
            "Context",
            "find",
            "",
            "user list entry point",
        ] {
            assert_eq!(subject(task), task);
        }
    }

    #[test]
    fn words_of_a_request_can_be_its_subject() {
        for (task, expected) in [
            ("Show me the main entry point.", "main entry point"),
            ("Task: Depends\nLocate the core logic.", "Depends"),
            ("Please help me fix this bug", "Please help me fix this bug"),
        ] {
            assert_eq!(subject(task), expected);
        }
    }

    #[test]
    fn code_is_never_dropped() {
        let task = "Please find where File::open and class_name are used in src/task.rs";
        let subject = subject(task);
        for name in ["File::open", "class_name", "src/task.rs"] {
            assert!(subject.contains(name), "{subject}");
        }
    }
}
