"""Repositories for the relationship benchmark: fixed by hash before any resolver was written.

`freeze` ranks the candidate names below by sha256 and pins each repository to its default branch of that day. The first
HOLDOUT usable ones per language are held out, the next DEVELOP are for development, together with the public repositories
that competing tools develop on (those can never be held out, since a competitor was tuned on them).
`fetch` clones the pinned commits and installs their dependencies without running any script of theirs.
`extend` holds out the next SECOND names of the same ranking: a second unseen set, for changes made after the first was opened.
Usage: python relations_corpus.py freeze | extend | fetch --split dev|holdout|holdout2 --home DIR
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

FILE = Path(__file__).resolve().parent.parent / "golden" / "relations_corpus.json"
HOLDOUT, DEVELOP, SECOND = 10, 6, 6
# Development or test repositories of codegraph (bench/corpus.toml) and Repowise (repos.toml, BENCHMARKS_METHODS.md).
RIVALS = {"typescript": ["sindresorhus/ky", "mobxjs/mobx", "pmndrs/zustand", "honojs/hono", "colinhacks/zod", "TypeStrong/typedoc"],
          "python": ["pallets/click", "encode/httpx", "pallets/werkzeug", "python-attrs/attrs", "fastapi/typer", "sqlalchemy/alembic"]}
CANDIDATES = {
    "typescript": """trpc/trpc nanostores/nanostores date-fns/date-fns remeda/remeda immerjs/immer pmndrs/jotai pmndrs/valtio
        statelyai/xstate TanStack/query tj/commander.js expressjs/express fastify/fastify koajs/koa axios/axios sindresorhus/p-queue
        sindresorhus/got sindresorhus/execa paulmillr/chokidar inversify/InversifyJS typeorm/typeorm typestack/class-validator
        MichalLytek/type-graphql microsoft/tsyringe kysely-org/kysely redis/ioredis winstonjs/winston knex/knex markedjs/marked
        markdown-it/markdown-it ReactiveX/rxjs reduxjs/redux-toolkit reduxjs/redux ianstormtaylor/superstruct gcanti/io-ts
        supermacro/neverthrow gvergnaud/ts-pattern jquense/yup hapijs/joi yargs/yargs cacjs/cac oclif/core bgub/eta
        handlebars-lang/handlebars.js primus/eventemitter3 isaacs/node-lru-cache isaacs/minimatch isaacs/node-glob npm/node-semver
        websockets/ws nodejs/undici dubzzz/fast-check motdotla/dotenv typestack/class-transformer typestack/routing-controllers""".split(),
    "python": """psf/requests pallets/flask pallets/jinja Textualize/rich python-poetry/poetry-core psf/black pytest-dev/pytest
        pytest-dev/pluggy marshmallow-code/marshmallow encode/starlette fastapi/fastapi tornadoweb/tornado aio-libs/aiohttp
        urllib3/urllib3 networkx/networkx celery/kombu andialbrecht/sqlparse scrapy/scrapy davidhalter/parso Delgan/loguru
        hynek/structlog arrow-py/arrow python-pendulum/pendulum dateutil/dateutil tox-dev/tox pypa/virtualenv wntrblm/nox
        pyinvoke/invoke paramiko/paramiko mahmoud/boltons pytoolz/toolz python-attrs/cattrs jd/tenacity tkem/cachetools
        gorakhargosh/watchdog redis/redis-py coleifer/peewee msiemens/tinydb python-trio/trio agronholm/anyio python-hyper/h11
        encode/uvicorn benoitc/gunicorn bottlepy/bottle falconry/falcon httpie/cli cookiecutter/cookiecutter mkdocs/mkdocs
        pygments/pygments pypa/packaging""".split()}
EXTENSIONS = {"typescript": (".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"), "python": (".py", ".pyi")}
GIT = ["git", "-c", "core.hooksPath=/dev/null", "-c", "core.symlinks=false", "-c", "core.autocrlf=false"]


def digest(name: str) -> str:
    return hashlib.sha256(("findex-relations-1:" + name.lower()).encode()).hexdigest()


def head(name: str) -> str | None:
    done = subprocess.run(["git", "ls-remote", f"https://github.com/{name}.git", "HEAD"], capture_output=True, text=True, timeout=120)
    return done.stdout.split()[0] if done.returncode == 0 and done.stdout.strip() else None


def freeze() -> None:
    out: dict = {"rule": f"candidates ranked by sha256('findex-relations-1:'+name); first {HOLDOUT} per language held out, next {DEVELOP} "
                         "plus the repositories competitors develop on are for development; default branch of 2026-12-25",
                 "holdout": {}, "dev": {}, "unreachable": []}
    with ThreadPoolExecutor(8) as pool:
        for language, names in CANDIDATES.items():
            ranked = sorted(names, key=digest)
            heads = dict(zip(ranked, pool.map(head, ranked)))
            out["unreachable"] += [n for n in ranked if not heads[n]]
            usable = [n for n in ranked if heads[n]]
            out["holdout"][language] = {n: heads[n] for n in usable[:HOLDOUT]}
            rivals = dict(zip(RIVALS[language], pool.map(head, RIVALS[language])))
            out["dev"][language] = {**{n: heads[n] for n in usable[HOLDOUT:HOLDOUT + DEVELOP]}, **{n: h for n, h in rivals.items() if h}}
    if FILE.exists():
        raise SystemExit("the corpus is frozen")
    FILE.write_text(json.dumps(out, indent=1) + "\n", encoding="utf-8", newline="\n")


def extend() -> None:
    corpus = json.loads(FILE.read_text(encoding="utf-8"))
    if "holdout2" in corpus:
        raise SystemExit("the second held-out set is frozen")
    corpus["holdout2"] = {}
    for language, names in CANDIDATES.items():
        used = {*corpus["holdout"][language], *corpus["dev"][language]}
        rest = [(n, head(n)) for n in sorted(names, key=digest) if n not in used][:SECOND + 4]
        corpus["holdout2"][language] = dict([(n, h) for n, h in rest if h][:SECOND])
    FILE.write_text(json.dumps(corpus, indent=1) + "\n", encoding="utf-8", newline="\n")


def place(home: Path, name: str) -> Path:
    return home / "repos" / name.replace("/", "__")


def install(tree: Path, language: str) -> str:
    """Dependencies only, so that the compiler knows external types. No script of the repository or a package runs."""
    env = {**os.environ, "CI": "1", "HUSKY": "0", "COREPACK_ENABLE_STRICT": "0"}
    run = lambda *c: subprocess.run(c, cwd=tree, env=env, capture_output=True, text=True, timeout=900)
    if language == "typescript":
        if (tree / "pnpm-lock.yaml").exists():
            tries = [["pnpm", "install", "--ignore-scripts", "--no-frozen-lockfile", "--config.manage-package-manager-versions=false"]]
        elif (tree / "yarn.lock").exists():
            tries = [["yarn", "install", "--ignore-scripts", "--ignore-engines", "--non-interactive"]]
        else:
            tries = []
        tries.append(["npm", "install", "--ignore-scripts", "--no-audit", "--no-fund", "--legacy-peer-deps", "--no-package-lock"])
        done = None
        for command in tries:
            done = run(*command)
            if done.returncode == 0:
                return command[0]
        # Workspaces of a package manager that is not here: the same packages through pnpm, with a written list of members.
        package = json.loads((tree / "package.json").read_text(encoding="utf-8"))
        members = package.get("workspaces", [])
        members = members.get("packages", []) if isinstance(members, dict) else members
        if members and not (tree / "pnpm-workspace.yaml").exists():
            (tree / "pnpm-workspace.yaml").write_text("packages:\n" + "".join(f"  - '{m}'\n" for m in members))
            package.pop("packageManager", None)
            (tree / "pnpm-lock.yaml").unlink(missing_ok=True)
            (tree / "package.json").write_text(json.dumps(package))
            done = run("pnpm", "install", "--ignore-scripts", "--no-frozen-lockfile")
            (tree / "pnpm-workspace.yaml").unlink()
            if done.returncode == 0:
                return "pnpm, members written"
        return "FAILED " + (done.stderr or done.stdout)[-200:].replace("\n", " ")
    # Python: the packages it names, never the project itself, whose build could run code.
    venv = tree.parent / (tree.name + ".venv")
    subprocess.run(["uv", "venv", "-q", "-p", "3.12", str(venv)], check=True)
    import tomllib
    wanted: list[str] = ["pytest"]
    project = tree / "pyproject.toml"
    if project.exists():
        data = tomllib.loads(project.read_text(encoding="utf-8"))
        wanted += data.get("project", {}).get("dependencies", [])
        for extra in data.get("project", {}).get("optional-dependencies", {}).values():
            wanted += extra
        for group in data.get("dependency-groups", {}).values():
            wanted += [d for d in group if isinstance(d, str)]
    kept, failed = 0, 0
    pin = ["uv", "pip", "install", "-q", "--only-binary", ":all:", "-p", str(venv / "bin" / "python")]
    if run(*pin, *wanted).returncode == 0:
        return f"uv {len(wanted)}"
    for one in dict.fromkeys(wanted):
        good = run(*pin, one).returncode == 0
        kept, failed = kept + good, failed + (not good)
    return f"uv {kept}, {failed} not installed"


def fetch(split: str, home: Path, only: list[str]) -> None:
    corpus = json.loads(FILE.read_text(encoding="utf-8"))[split]

    def one(item: tuple[str, str, str]) -> str:
        language, name, commit = item
        tree = place(home, name)
        if not (tree.parent / (tree.name + ".ready")).exists():
            shutil.rmtree(tree, ignore_errors=True)
            tree.mkdir(parents=True)
            for step in (["init", "-q"], ["fetch", "-q", "--depth", "1", f"https://github.com/{name}.git", commit], ["checkout", "-q", "FETCH_HEAD"]):
                done = subprocess.run([*GIT, "-C", str(tree), *step], capture_output=True, text=True)
                if done.returncode:
                    return f"FAILED {name}: {done.stderr[-200:]}"
            note = install(tree, language)
            subprocess.run([*GIT, "-C", str(tree), "checkout", "-q", "--", "."])
            (tree.parent / (tree.name + ".ready")).write_text(note)
        listed = subprocess.run([*GIT, "-C", str(tree), "ls-files"], capture_output=True, text=True).stdout.split("\n")
        count = sum(f.endswith(EXTENSIONS[language]) for f in listed)
        return f"{name} files={count} {(tree.parent / (tree.name + '.ready')).read_text()}"

    items = [(l, n, c) for l, repos in corpus.items() for n, c in repos.items() if not only or n in only]
    with ThreadPoolExecutor(4) as pool:
        for line in pool.map(one, items):
            print(line, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("freeze", "extend", "fetch"))
    parser.add_argument("--split", choices=("dev", "holdout", "holdout2"), default="dev")
    parser.add_argument("--home", type=Path)
    parser.add_argument("only", nargs="*")
    options = parser.parse_args()
    freeze() if options.command == "freeze" else extend() if options.command == "extend" else fetch(options.split, options.home, options.only)
    sys.exit(0)
