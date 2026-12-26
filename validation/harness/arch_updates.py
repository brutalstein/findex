"""Is an index that followed a project the same as a new one? arch_updates.py FINDEX REPOSITORY WORK [COMMITS]

Walks a clone of REPOSITORY back and forth through its history (checkouts, as in switching branches), kills some of the updates
half way, and compares the whole answer with that of a new index of the same commit."""
import json, os, pathlib, random, shutil, subprocess, sys, time

exe, repository, work, count = os.path.abspath(sys.argv[1]), sys.argv[2], pathlib.Path(sys.argv[3]), int(sys.argv[4]) if len(sys.argv) > 4 else 12
work.mkdir(parents=True)
tree = work / "tree"
subprocess.run(["git", "clone", "-q", "--no-hardlinks", repository, str(tree)], check=True)
commits = subprocess.run(["git", "log", "--format=%H", "--all"], cwd=tree, capture_output=True, text=True, check=True).stdout.split()
pick = random.Random(1)
chosen = pick.sample(commits, min(count, len(commits)))


def answer(state):
    env = {**os.environ, "XDG_CACHE_HOME": str(state), "LOCALAPPDATA": str(state)}
    began = time.perf_counter()
    done = subprocess.run([exe, "architecture", "--json", "--budget", "16000"], cwd=tree, env=env, capture_output=True, text=True, check=True)
    found = json.loads(done.stdout)
    return {k: v for k, v in found.items() if k != "snapshot"}, found.get("snapshot"), time.perf_counter() - began


same, killed, updates, news = 0, 0, [], []
answer(work / "kept")
for number, commit in enumerate(chosen):
    subprocess.run(["git", "checkout", "-q", "-f", commit], cwd=tree, check=True)
    if number % 2:
        env = {**os.environ, "XDG_CACHE_HOME": str(work / "kept"), "LOCALAPPDATA": str(work / "kept")}
        process = subprocess.Popen([exe, "index"], cwd=tree, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(pick.uniform(0.01, 0.15))
        killed += process.poll() is None
        process.kill()
        process.wait()
    kept, first, seconds = answer(work / "kept")
    updates.append(seconds)
    fresh, second, seconds = answer(work / f"new{number}")
    news.append(seconds)
    shutil.rmtree(work / f"new{number}")
    same += kept == fresh
    if kept != fresh:
        print("different at", commit, [k for k in fresh if kept.get(k) != fresh[k]])
    if first != second:
        print("snapshot ids differ at", commit)
print(json.dumps({"checkouts": len(chosen), "same": same, "updates killed": killed, "update_s_median": sorted(updates)[len(updates) // 2], "new_s_median": sorted(news)[len(news) // 2]}))
