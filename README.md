<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cover-dark.png">
  <img src="docs/assets/cover-light.png" width="100%" alt="findex. Finds the right file in your code, so your coding agent doesn't have to guess. Below, all 11,177 lines of the Python library requests drawn as thin grey bars, with the eleven places Findex returned for one question marked in yellow.">
</picture>

Watch a coding agent open a repository it has never seen. It greps for a word, gets sixty hits, opens four files,
and finds out the code it wanted was in a fifth. You wait, and you pay for all of it.

Findex is a small Windows program that answers that first question properly. It keeps an index of your project on your
own disk and tells Claude Code or Codex which file to open and which line to start at. You can also ask it yourself:

```console
> findex context "who calls `should_strip_auth`"

definition  src/requests/sessions.py:128-158    def should_strip_auth(self, old_url, new_url):
call        src/requests/sessions.py:290        if "Authorization" in headers and self.should_strip_auth(
call test   tests/test_requests.py:1916         assert s.should_strip_auth(
...
coverage `should_strip_auth`: all 2 indexed files containing it were scanned; every code occurrence is shown
```

<sub>Real output, trimmed to fit and lined up. The picture above is the same answer drawn on the whole library.</sub>

The last line matters most. When Findex has seen every use of a name it says so, and when it hasn't, it says
that instead. An agent that knows the list is complete can stop looking.

## Install

There is no signed release yet, so you build it. You need Windows 10 or 11 on x64 and Rust 1.89 or newer (MSVC).

```powershell
cargo build --release -p findex
```

Put `target\release\findex.exe` somewhere on your `PATH`, or point `FINDEX_BIN` at it. Then connect your agent.

**Claude Code**

```powershell
claude plugin marketplace add brutalstein/findex
```

```powershell
claude plugin install findex@findex-marketplace
```

**Codex**

```powershell
.\plugin\scripts\install-codex.ps1 -Binary C:\Tools\findex\findex.exe
```

After that, just ask your agent about the code. It calls Findex on its own when it needs to find something.

## Does it find the right file?

[Semble](https://github.com/MinishLab/semble) is another local code search tool, and a good one. Its authors publish the
benchmark they use: real questions about 63 open source projects, each with the files that answer it. I tuned Findex on
21 of those projects and tested it on the other 42.

The question was simple: is the first file it names a correct one?

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/right-file-dark.png">
  <img src="docs/assets/right-file-light.png" width="100%" alt="Right file first, 832 questions. As published: Findex with the local model 82.1%, Findex 78.4%, Semble 75.7%. Worded like an agent: Findex with the local model 80.2%, Findex 76.7%, Semble 67.4%.">
</picture>

The right half is closer to real use. People type "session cookies". Agents type "Find the code responsible for session
cookies. I need to modify it, so list the most relevant files first." All those extra words are in your code too, and they
drag a search off course. Findex works out which part is the question and ignores the rest.

### Where the lead is real, and where it isn't

A few points can be luck. Each line below shows the range the true difference probably sits in. A filled dot means the
whole range is on one side of zero. A hollow dot means I can't rule out a tie.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/margins-dark.png">
  <img src="docs/assets/margins-light.png" width="100%" alt="Difference from Semble in percentage points, with the model and without. Agent-worded questions +12.7 and +9.2, both clear of zero. Published questions +6.4, clear of zero, and +2.6, not clear. Commit messages +5.5 and +7.3, not clear. GitHub issues +3.3 and −2.5, not clear.">
</picture>

So Findex is ahead on this benchmark, and further ahead when an agent is asking. On real commit messages and GitHub issues
the two are too close to call.

### Speed

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/speed-dark.png">
  <img src="docs/assets/speed-light.png" width="100%" alt="Median time per question: Findex before this release 17.9 ms, Findex now 6.1 ms, Semble 2.2 ms.">
</picture>

Semble is still faster. Some of the gap is a choice: before Findex shows a line, it reads that file again and
checks that the line is still there. A security update to SQLite, made after this chart, adds about half a
millisecond.

### Looking up a name

An older test, from October: 55 lookups of a specific function or type, against two tools that build a graph of your code.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/lookups-dark.png">
  <img src="docs/assets/lookups-light.png" width="100%" alt="Right file first: Findex 98.2%, codebase-memory 85.5%, Graphify 87.3%. Tokens per answer: Findex 222, codebase-memory 240, Graphify 2,663.">
</picture>

I wrote those questions myself, so give this one less weight than the others.

### Before you quote these numbers

- The agent wording comes from templates I wrote, not from recorded agent sessions.
- This was the second time I scored those 42 projects, after improving the ranking in between.
- Finding a file is not finishing a task. In 108 Claude Code sessions, Findex cut tokens by 23.7% on navigation
  questions and saved nothing on concept questions or code changes. In small bug-fixing trials the results went both ways.

Every raw result is in the repository, including the bad ones:
[this round](validation/results/20261225-round2/NOTE.md), [name lookups](validation/results/20261027-performance-comparison/NOTE.md),
[everything else](docs/EVIDENCE.md).

## What you can ask

```powershell
findex context "where do we retry failed uploads"
```

```powershell
findex context "tests for invoice parsing"
```

```powershell
findex context "src/checkout.ts:42"
```

A plain question gets you a ranked list of files. A name gets you its definition and its callers. A path with a line number
gets you that spot. You can paste in a whole bug report, up to 8,000 bytes. Requests can be in English or Turkish, though the
subject has to use words that appear in your code.

It understands definitions in Rust, Python, JavaScript, TypeScript, C, C++, Go, Java and C#. Other text files are searched as
text. The [reference](docs/reference.md) covers the remaining commands, including importing compiler data for exact
symbol lookups.

## The optional model

Findex works without any model. To get the result in the top bar of the charts, add a 17.6 MB table of word meanings.
It runs on your machine, and nothing is sent anywhere.

Download `model.safetensors` and `tokenizer.json` from
[minishlab/blink-code-16M-int8](https://huggingface.co/minishlab/blink-code-16M-int8) (MIT, revision `fab6ed20`), put them in
a folder called `findex-model` next to `findex.exe`, and run `findex index` again. Findex checks both files against known
hashes and ignores them if they don't match.

## What happens to your code

It stays on your disk. Findex has no server, no account and no telemetry, and it never downloads anything. Your agent is
a different matter: whatever Findex shows it can go to its provider, just like any file it opens.

Files matched by `.gitignore`, `.env` files and common key files are left out. The key check only looks at file names, so it is not a secret scanner. OneDrive files that only exist in the cloud
are skipped, not downloaded. Delete a file and its text is wiped from the index too. `findex forget` removes the whole thing.
Details are in [SECURITY.md](SECURITY.md).

## What it can't do

- It only runs on Windows.
- Callers are matched by name. Two unrelated functions called `run` can both show up, and Findex marks what it isn't sure of.
- If you describe a concept in Turkish, it won't find code written in English.
- The program isn't code-signed, so Windows may warn you about it.

## Working on it

```powershell
cargo test --workspace --all-targets
```

[Architecture](docs/architecture.md) explains how the pieces fit, [CONTRIBUTING](CONTRIBUTING.md) covers the rules, and the
[changelog](CHANGELOG.md) lists what changed. If you touch the ranking, bring measurements. The images on this page are
drawn from the result files by [`docs/assets/render.py`](docs/assets/render.py).

MIT licensed. Findex is independent and has no affiliation with Anthropic, OpenAI or the Semble authors.
