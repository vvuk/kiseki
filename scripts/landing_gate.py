#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The gate runner: every validation run and every landing of an agent.
Run it as scripts/landing-gate.sh. Standard library only.
docs/development.md "The gate runner" describes it; `--help` prints USAGE.
"""

import datetime
import fcntl
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from comment_only import same_code

USAGE = """\
Usage: scripts/landing-gate.sh [WORD...]

Three stages; the first failure stops the run:
  1. side by side: the static checks of every part (fmt, clippy, the no_std
     build, the firmware's fmt, the web front end), then fw-config
  2. side by side: the host tests, the firmware's tests, its images, the
     Miri lines
  3. alone: the serial step (cargo test-realtime)

Parts, on by default:

  fw-config  the build tool's resolve lines (check-fw-config.sh)
  host       check-host.sh lint, then its tests: without land
             `cargo test-quick` and the doc-tests; with land
             `cargo test-gate` on the tests selected by change, the
             doc-tests, and the serial step on the same selection

Tests selected by change (scripts/affected-filter.sh, compared with
main): the tests of the crates the branch changed and of every crate
that depends on them, less the sweeps (.config/sweep-tier.txt) none of
whose inputs changed. A crate's Cargo.toml, a changed path outside
`crates/` that is not documentation, or no change at all, selects every
test; documentation only selects none.

A change of comments only (scripts/comment_only.py: every changed file is
documentation, or a .rs, .kdl, .slint or .toml file whose code is the
same) runs the static checks, fw-config and `cargo test-quick` on the
selection, whatever words name: no slow tests, serial step, firmware or
Miri. `full` switches this off.

Words:

  no-fw-config, no-host  leave that part out (e.g. a documentation-only
           change); refused with land
  affected without land: `cargo test-quick` on the tests selected by
           change, for iterating
  full     every host test and the whole serial step, no selection
  fw       the normal firmware checks (check-fw.sh)
  fw-full  every firmware variation (instead of fw)
  web      the web front end (check-web.sh)
  miri     the Miri lines (check-miri.sh); with land, required when the
           branch touches what they cover (MIRI_PATHS): the gate refuses
           to start without it or skip-miri
  skip-miri  run no Miri and do not refuse for Miri's paths: only when the
           user has said to land this branch without Miri
  land     the landing gate: something to land, an empty working copy; a
           branch that is not on the current `main` is rebased onto it.
           Once everything has passed, `main` is advanced to the tested
           commit (`@-`). Nothing else but docs-land moves main.
  all      fw web miri
  host, fw-config  the default parts, named explicitly
  docs-land  a mode of its own, with no other word: lands a branch whose
           every changed path is documentation: a regular file named
           `*.md`, or `*.txt` outside `crates/`, `fw/`, `web/`, `data/` and
           `.config/`. No check runs, and it waits for no other run. Any
           other path is refused (exit 3): land such a branch with `land`.

One run with checks at a time on this machine: a run waits for the lock (up
to 90 minutes, printing the holder); a waiting land goes first. A run
without any check takes no lock. The checks run in a workspace of the
gate's own, kiseki-ws-gate beside the main checkout, which keeps its build
directories from run to run: yours is free during the run, only do not
rewrite the commits that are being landed.

At the end the run prints the mode, each part's duration and the total:
give these to the user. Every run adds a line to gate-runs.jsonl in
~/.local/state/kiseki/ and keeps its output in gate-runs/ beside it.

Exit status: 0 passed (and landed with land or docs-land); 1 a check
failed or changed the files under test, or the temporary directory has too
few free inodes; 2 usage; 3 the
branch is not ready (nothing to land, working copy not empty, conflicts,
also after the rebase onto main; the branch was rewritten or main moved
during the run); 75 the wait for the run lock ran out (nothing was run); 130
interrupted by a signal (main was not moved).
"""

ROOT = Path(__file__).resolve().parent.parent


def main_checkout():
    """The repository's first workspace: the others name it in .jj/repo."""
    repo = ROOT / ".jj/repo"
    return ROOT if not repo.is_file() else (ROOT / ".jj" / repo.read_text().strip()).resolve().parent.parent


# The workspace the checks run in, used under LOCK only: always the same
# one, so that cargo finds what earlier runs built, and only one copy of it
# is on the disk.
TREE = main_checkout().parent / f"{main_checkout().name}-ws-gate"
TREE_NAME = "landing-gate"
# What stays there between runs, anywhere in the tree, and how much of it
# may be there when a run starts.
CACHES = ("target", "node_modules")
CACHE_LIMIT_GB = 60


def cache_limit():
    v = os.environ.get("KISEKI_GATE_CACHE_GB") or CACHE_LIMIT_GB
    try:
        if float(v) > 0:
            return float(v)
    except ValueError:
        pass
    raise Stop(USAGE_ERROR, "usage", f"KISEKI_GATE_CACHE_GB must be a number of GB above 0, not '{v}'")
# Overridden by the gate's own tests only.
LOCK_DIR = Path(os.environ.get("KISEKI_GATE_LOCK_DIR", "/tmp"))
STATE = Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local/state") / "kiseki"

# The locks (flock; released when the gate and its watcher have ended,
# whatever the way):
# - LOCK: one run with checks at a time. The holder writes LOCK.info. A
#   waiting `land` keeps LOCK.land.<pid> with its process start time; other
#   runs do not try the lock while such a process lives.
# - MAIN_LOCK: held for the moment in which `land` or `docs-land` moves
#   main. A docs-land takes only this one, so main can move during a landing
#   run, by documentation only: finish_landing() allows for that.
LOCK = LOCK_DIR / f"kiseki-landing-gate-{os.getuid()}.lock"
INFO = Path(f"{LOCK}.info")
MAIN_LOCK = LOCK_DIR / f"kiseki-landing-main-{os.getuid()}.lock"
WAIT_LIMIT = 90 * 60
POLL = 2
# Free inodes the temporary directory must have before the checks start.
MIN_INODES = 50_000
STEP_TIMEOUT = 600
# The runs whose output is kept.
KEEP_LOGS = 50
# The serial step waits until the machine uses less than this share of its
# CPUs, but at most this many seconds.
QUIET_SHARE = 0.4
QUIET_LIMIT = int(os.environ.get("KISEKI_GATE_QUIET_LIMIT", "120"))  # the gate's own tests: 0

# Paths whose change requires the Miri lines at landing (AGENTS.md "Checks").
MIRI_PATHS = [
    "fw/kiseki-fw-support",
    "crates/kiseki-fw-core",
    "crates/kiseki-proto",
    "crates/kiseki-motion-eval",
    "crates/kiseki-link",
    "crates/kiseki-stage",
    "scripts/check-miri.sh",
]

SIGNALS = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)
FAILED, USAGE_ERROR, NOT_READY, BUSY, INTERRUPTED = 1, 2, 3, 75, 130


class Stop(Exception):
    """Ends the run with this exit status, outcome (for the record) and message."""

    def __init__(self, code, outcome, message):
        super().__init__(message)
        self.code, self.outcome = code, outcome


def refuse(message):
    raise Stop(NOT_READY, "refused", message)


class Interrupted(BaseException):
    pass


def ignore_signals():
    for s in SIGNALS:
        signal.signal(s, signal.SIG_IGN)


def emit(data):
    """To standard output. When nobody can read it any more the run goes on."""
    try:
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()
    except OSError:
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())


def say(text=""):
    emit(f"{text}\n".encode())


# A signal only sets this; pause() and output() act on it, so that no jj
# command and no start of a part is cut off half-way.
signalled = False


def stop_if_signalled():
    if signalled:
        raise Interrupted


def pause(seconds):
    stop_if_signalled()
    time.sleep(seconds)
    stop_if_signalled()


def fmt_secs(s):
    s = round(s)
    return f"{s // 60}m {s % 60:02}s" if s >= 60 else f"{s} s"


# --- Words ------------------------------------------------------------------
class Words:
    KNOWN = {
        "host", "no-host", "fw-config", "no-fw-config", "affected", "full", "fw",
        "fw-full", "web", "miri", "skip-miri", "land", "docs-land", "all",
    }

    def __init__(self, args):
        w = self.given = list(args)
        unknown = [a for a in w if a not in self.KNOWN]
        if unknown:
            self.bad(f"unknown word '{unknown[0]}' (--help lists them)")
        has = w.__contains__
        for a, b in [("miri", "skip-miri"), ("host", "no-host"),
                     ("fw-config", "no-fw-config"), ("full", "affected")]:
            if has(a) and has(b):
                self.bad(f"'{a}' and '{b}' together")
        if has("no-host") and (has("affected") or has("full")):
            self.bad("'affected' and 'full' are about the host tests: not with 'no-host'")
        self.docs_land = has("docs-land")
        if self.docs_land and len(w) > 1:
            self.bad("'docs-land' is a mode of its own: no other word with it")
        self.land = has("land")
        if self.land and (has("no-host") or has("no-fw-config")):
            self.bad("'land' runs every part: not with 'no-host' or 'no-fw-config'")
        self.host = not (has("no-host") or self.docs_land)
        self.fw_config = not (has("no-fw-config") or self.docs_land)
        self.fw = "full" if has("fw-full") else "normal" if has("fw") or has("all") else ""
        self.web = has("web") or has("all")
        self.miri = (has("miri") or has("all")) and not has("skip-miri")
        self.skip_miri = has("skip-miri")
        self.full = has("full")
        # The host tests are those selected by change.
        self.select = self.host and not self.full and (self.land or has("affected"))
        self.landing = self.land or self.docs_land
        self.checks = bool(self.host or self.fw_config or self.fw or self.web or self.miri)

    @staticmethod
    def bad(message):
        raise Stop(USAGE_ERROR, "usage", message)


# The commit whose files a run checks: @- when the working copy is the usual
# empty commit.
TESTED = "coalesce(@ ~ empty(), @-)"


# --- jj ---------------------------------------------------------------------
def output(cmd, cwd=ROOT, **kw):
    """What the command prints; its messages only show when it fails."""
    stop_if_signalled()
    return subprocess.run(cmd, cwd=cwd, check=True, capture_output=True, text=True,
                          start_new_session=True, **kw).stdout


def rev(revset, template="commit_id"):
    """The template for each revision of the revset, one per line; the
    working copy is not looked at."""
    return output(["jj", "--ignore-working-copy", "log", "--no-graph", "-r", revset,
                   "-T", f'{template} ++ "\\n"']).split()


def snapshot():
    """Takes the working copy into jj; the commit it is now."""
    output(["jj", "status"])
    return rev("@")[0]


def not_docs(start, end, at=ROOT):
    """The changed paths from start to end that are not documentation, by
    the script of the workspace `at`."""
    env = {**os.environ, "KISEKI_AFFECTED_REV": start, "KISEKI_AFFECTED_TO": end}
    return output([at / "scripts/affected-filter.sh", "--not-docs"], cwd=at, env=env).splitlines()


def comment_only(start, end):
    """Whether everything changed from start to end is documentation or
    comments, with at least one file that is not documentation."""
    paths = sorted(set(not_docs(start, end)))

    def text(at, path):
        r = subprocess.run(["jj", "--ignore-working-copy", "file", "show", "-r", at, f'root:"{path}"'],
                           cwd=ROOT, capture_output=True)
        return r.stdout.decode() if r.returncode == 0 else None

    for path in paths:
        try:
            if '"' in path or not path.endswith((".rs", ".kdl", ".slint", ".toml")):
                return False
            old, new = text(start, path), text(end, path)
            if old is None or new is None or not same_code(path, old, new):
                return False
        except UnicodeDecodeError:
            return False
    return bool(paths)


# --- The tree under test ----------------------------------------------------
TREE_MARK = "landing gate: the files under test (made by scripts/landing_gate.py; not a change)"


def tree_output(*cmd):
    """A jj command in TREE."""
    try:
        return output(["jj", *cmd], cwd=TREE)
    except subprocess.CalledProcessError as e:
        refuse(f"the gate's workspace is broken (jj {cmd[0]}: {(e.stderr or '').strip()}).\n"
               f"Remove the directory {TREE} and run the gate again; the next build is then a full one.")


def files_of(commit):
    return {p for p in tree_output("--ignore-working-copy", "file", "list", "-r", commit, "-T", 'path ++ "\\0"').split("\0") if p}


def delete(path):
    """A file, a link or a whole directory, also one that is read-only."""
    def remove():
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
        else:
            path.unlink(missing_ok=True)
    try:
        try:
            remove()
        except PermissionError:
            path.parent.chmod(0o755)
            if path.is_dir() and not path.is_symlink():
                path.chmod(0o755)
                for top, dirs, _ in os.walk(path):
                    for d in dirs:
                        if not (Path(top) / d).is_symlink():
                            (Path(top) / d).chmod(0o755)
            remove()
    except OSError as e:
        refuse(f"the gate's workspace has something that cannot be deleted: {e}")


def clean(known):
    """Deletes from TREE all but these files and the caches beside them."""
    dirs_known = {str(d) for p in known for d in Path(p).parents} | {"."}
    for top, dirs, files in os.walk(TREE):
        at = Path(top)
        keep = []
        for name in dirs + files:
            path = at / name
            rel = str(path.relative_to(TREE))
            if at == TREE and name == ".jj":
                continue
            if name in files or path.is_symlink():
                if rel in known:
                    continue
            else:
                if rel in dirs_known:
                    keep.append(name)
                    continue
                if name in CACHES:
                    continue
            delete(path)
        dirs[:] = keep


def claim_tree():
    """Makes sure that TREE is the gate's workspace, or makes it. Nothing in
    a directory that is something else is touched."""
    if ROOT == TREE:
        refuse(f"{TREE} is the gate's own workspace: run the gate in the branch's.")
    root = dict(line.split("\t") for line in output(
        ["jj", "--ignore-working-copy", "workspace", "list", "-T", 'name ++ "\\t" ++ root ++ "\\n"']).splitlines()).get(TREE_NAME)
    if root and Path(root).resolve() != TREE.resolve():
        refuse(f"the jj workspace name '{TREE_NAME}' is the gate's, for {TREE}, and {root} has it.\n"
               f"Rename that one there (jj workspace rename NAME).")
    if TREE.exists() and any(TREE.iterdir()):
        # The recorded roots do not tell which workspace the directory is
        # now: its own `@` does.
        if not root or not (TREE / ".jj").is_dir() \
                or tree_output("--ignore-working-copy", "log", "--no-graph", "-r", "@", "-T", "commit_id") not in rev(f"{TREE_NAME}@"):
            refuse(f"{TREE} is where the gate runs its checks, and it is something else (not the jj\n"
                   f"workspace '{TREE_NAME}'). Move it away, or remove it if nothing in it is needed.")
        return
    if root:
        # Its directory was removed.
        old = rev(f'{TREE_NAME}@ & description(substring:"{TREE_MARK}")')
        output(["jj", "--ignore-working-copy", "workspace", "forget", TREE_NAME])
        if old:
            output(["jj", "--ignore-working-copy", "abandon", *old])
    say(f"landing-gate: making the workspace the checks run in, {TREE}; its first build is a full one")
    # Not colocated: git would keep a removed directory registered. The
    # sparse patterns would be the branch workspace's.
    output(["jj", "workspace", "add", "--name", TREE_NAME, "-r", "main", "-m", TREE_MARK,
            "--no-colocate", "--sparse-patterns", "full", str(TREE)])


def prepare_tree(commit):
    """Makes TREE hold the files of this commit and the caches, no more.
    Files that are already right are not written, so cargo sees what
    changed since the last run by its time, as in any workspace."""
    tree_output("workspace", "update-stale")
    # First what jj does not see (files .gitignore names, and big ones): it
    # would not write over them.
    clean(files_of(f"{TREE_NAME}@"))
    # Its commit is on its own beside the branch: nothing done to the branch
    # reaches these files during the run.
    tree_output("restore", "--from", commit)
    clean(files_of(commit))
    # The tests' own directories: a file of an earlier run must not decide
    # a test of this one.
    for d in (TREE / "target/tmp", TREE / "fw/target/tmp"):
        delete(d)
    wrong = tree_changes(commit)
    if wrong:
        refuse("the gate's workspace does not have the files of the tested commit:\n" + "\n".join(f"  {w}" for w in wrong[:20]))


def tree_changes(commit):
    """What differs in TREE from the files of the commit."""
    tree_output("status")
    return tree_output("--ignore-working-copy", "diff", "--from", commit, "--to", f"{TREE_NAME}@", "--summary").splitlines()


def caches():
    found = []
    for top, dirs, _ in os.walk(TREE):
        found += [Path(top) / d for d in dirs if d in CACHES and not (Path(top) / d).is_symlink()]
        dirs[:] = [d for d in dirs if d not in CACHES]
    return found


def cache_gb():
    found = caches()
    if not found:
        return 0.0
    # A directory it cannot read is only left out.
    r = subprocess.run(["du", "-skc", *found], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    return int(r.stdout.splitlines()[-1].split()[0]) / 2**20  # the total


def trim_caches(limit):
    """Cargo never removes what it built. Every run adds builds of this
    repository's own crates; those go first, the dependencies stay."""
    size = cache_gb()
    if size > limit:
        for c in caches():
            for d in [*c.glob("**/build/kiseki-*"), *c.glob("**/incremental")]:
                delete(d)
        left = cache_gb()
        if left > limit * 2 / 3:
            for c in caches():
                delete(c)
            left = cache_gb()
        say(f"note: the gate's build directories had {size:.0f} GB (limit {limit:g}); cleared to {left:.0f} GB")
        size = left
    return round(size, 1)


# --- Locks ------------------------------------------------------------------
def start_time(pid):
    """The start time of a process; None if it is gone or a zombie."""
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
    except (OSError, IndexError):
        return None
    return None if fields[0] == "Z" else fields[19]


def land_waiting():
    waiting = False
    for m in LOCK.parent.glob(f"{LOCK.name}.land.*"):
        t = start_time(m.suffix[1:])
        try:
            if t is not None and m.read_text().strip() == t:
                waiting = True
            else:
                m.unlink()
        except FileNotFoundError:
            pass
    return waiting


def try_lock(f):
    try:
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except BlockingIOError:
        return False


def take_lock(land):
    """Waits for LOCK; the open file that holds it."""
    f = open(LOCK, "a")
    marker = Path(f"{LOCK}.land.{os.getpid()}")
    try:
        if land:
            # Moved into place: a waiter never sees a marker without content.
            new = Path(f"{LOCK}.new.{os.getpid()}")
            new.write_text(start_time(os.getpid()))
            new.rename(marker)
        deadline, shown = time.monotonic() + WAIT_LIMIT, None
        while True:
            if not land and land_waiting():
                why = "a landing is waiting and goes first"
            elif try_lock(f):
                return f
            else:
                try:
                    why = "holder: " + INFO.read_text().strip()
                except OSError:
                    why = "holder: unknown"
            if time.monotonic() >= deadline:
                raise Stop(BUSY, "lock-timeout",
                           f"gave up after {fmt_secs(WAIT_LIMIT)} waiting for the lock. Nothing was run.\n"
                           f"  {why}\nRun this same command again later.")
            if why != shown:
                say(f"landing-gate: {time.strftime('%T')} waiting for the lock "
                    f"(up to {fmt_secs(WAIT_LIMIT)} in all); {why}")
                shown = why
            pause(POLL)
    finally:
        marker.unlink(missing_ok=True)


def take_main_lock():
    f = open(MAIN_LOCK, "a")
    for _ in range(300):
        if try_lock(f):
            return f
        pause(1)
    raise Stop(NOT_READY, "lock-timeout", f"{MAIN_LOCK} is held for 5 minutes; it should take seconds. main was not moved.")


# --- Processes of the parts -------------------------------------------------
def signal_sessions(sessions, sig):
    """Signals every process of these sessions; whether there was one."""
    found = False
    for p in Path("/proc").glob("[0-9]*"):
        try:
            fields = (p / "stat").read_text().rsplit(") ", 1)[1].split()
            if int(fields[3]) in sessions and fields[0] != "Z":
                os.kill(int(p.name), sig)
                found = True
        except (OSError, IndexError):
            pass
    return found


def end_sessions(sessions):
    """SIGTERM to all (nextest then ends its tests by itself), SIGKILL to
    what is left after 10 s."""
    if not sessions:
        return
    signal_sessions(sessions, signal.SIGTERM)
    for _ in range(50):
        if not signal_sessions(sessions, 0):
            return
        time.sleep(0.2)
    signal_sessions(sessions, signal.SIGKILL)


def watch():
    """The watcher, a process of its own: when the gate is gone (its pipe
    ends) it ends the parts still running, then lets go of the lock it
    shares with the gate. Reads `+SESSION` and `-SESSION` lines."""
    sessions = set()
    for line in sys.stdin:
        (sessions.add if line[0] == "+" else sessions.discard)(int(line[1:]))
    end_sessions(sessions)


# --- Parts ------------------------------------------------------------------
class Part:
    """A chain of commands run in turn, its output in one log file."""

    watcher = None

    def __init__(self, name, *cmds, nice=0):
        self.name, self.cmds, self.nice = name, list(cmds), nice
        self.proc = self.begun = self.ended = None
        self.result = "not run"

    def start(self, log_dir):
        self.log = log_dir / (re.sub(r"[^a-z0-9]+", "-", self.name.lower()).strip("-") + ".log")
        self.begun = time.monotonic()
        self.file = open(self.log, "wb")
        self.result = "running"
        self._next()

    def _next(self):
        cmd = [str(c) for c in self.cmds.pop(0)]
        if self.nice:
            cmd = ["nice", "-n", str(self.nice), *cmd]
        # A session of its own: `timeout` and nextest make process groups
        # of their own, and signal_sessions() finds them all.
        self.proc = subprocess.Popen(cmd, cwd=TREE, env={**os.environ, "PWD": str(TREE)},
                                     stdin=subprocess.DEVNULL, stdout=self.file, stderr=subprocess.STDOUT,
                                     start_new_session=True)
        self._tell_watcher("+")

    def _tell_watcher(self, sign):
        try:
            Part.watcher.stdin.write(f"{sign}{self.proc.pid}\n")
            Part.watcher.stdin.flush()
        except OSError:
            pass  # Only a gate killed with SIGKILL needs it.

    def poll(self):
        """Moves on; True while it runs."""
        if self.result != "running":
            return False
        code = self.proc.poll()
        if code is None:
            return True
        self._tell_watcher("-")
        if code == 0 and self.cmds:
            self._next()
            return True
        self._end("passed" if code == 0 else "FAILED")
        return False

    def _end(self, result):
        self.result, self.ended = result, time.monotonic()
        self.file.close()

    @staticmethod
    def stop(parts):
        """Ends those still running, all at once."""
        running = [p for p in parts if p.result == "running"]
        end_sessions({p.proc.pid for p in running})
        for p in running:
            p.proc.wait()
            p._tell_watcher("-")
            p._end("stopped")

    @property
    def seconds(self):
        return (self.ended or time.monotonic()) - self.begun if self.begun else 0

    def failures(self):
        """The names of failed tests and steps in the log."""
        text = re.sub(r"\x1b\[[0-9;]*m", "", self.log.read_text(errors="replace"))
        found = re.findall(r"^ +(?:FAIL|TIMEOUT|ABORT|SIG[A-Z]+) \[[^\]]*\] +(?:\([^)]*\) +)?(.+)$"
                           r"|^ FAIL  (.+)$|^test (.+) \.\.\. FAILED$|^FAILED: (.+)$", text, re.M)
        return list(dict.fromkeys("".join(f).strip() for f in found))


def busy_share(seconds=2.0):
    """The share of the machine's CPU time in use over the next seconds."""
    def sample():
        v = [int(x) for x in Path("/proc/stat").read_text().split("\n", 1)[0].split()[1:9]]
        return sum(v), v[3] + v[4]
    total, idle = sample()
    time.sleep(seconds)
    total2, idle2 = sample()
    return 1 - (idle2 - idle) / max(1, total2 - total)


# --- The run ----------------------------------------------------------------
class Run:
    def __init__(self, words):
        self.words = words
        self.parts, self.notes, self.why = [], [], []
        self.lock = None
        self.light = False
        self.selection = ""
        self.tests_line = self.serial_line = ""
        self.began = self.locked = time.monotonic()
        self.tested = self.fork = None
        now = datetime.datetime.now().astimezone()
        self.log_dir = STATE / "gate-runs" / f"{now:%Y%m%d-%H%M%S}-{os.getpid()}"
        self.record = {
            "start": now.isoformat(timespec="seconds"),
            "workspace": ROOT.name,
            "words": words.given,
            "mode": "docs-land" if words.docs_land else "land" if words.land else "validation",
        }

    def note(self, text):
        self.notes.append(text)
        say(f"note: {text}")

    # --- Preflight
    def ready(self):
        """Refuses a branch that no wait and no rebase would make ready."""
        now = snapshot()
        w = self.words
        if w.landing:
            if not rev("main..@ ~ empty()"):
                refuse("nothing between main and the working copy: nothing to land.")
            if not rev("@ & empty()"):
                refuse("landing needs an empty working copy (the tested commit is @-). Commit first (jj commit).")
        if rev("main..@ & conflicts()"):
            refuse("the branch has conflicted commits (jj log -r 'main..@'); resolve them first.")
        parents = rev("@-")
        if w.landing and len(parents) != 1:
            refuse("the working copy has several parents: which one to land is not clear.")
        self.tested = parents[0] if w.landing else now
        self.record["change"], self.record["commit"] = rev(TESTED, 'change_id.short() ++ " " ++ commit_id.short()')[:2]
        forks = rev("heads(::@ & ::main)")
        # Several: against main the difference can only be larger.
        self.fork = forks[0] if len(forks) == 1 else rev("main")[0]
        if len(forks) > 1:
            self.note("the branch and main have several latest common ancestors; what changed is taken against main")
        self.changed = output(["jj", "--ignore-working-copy", "diff", "--from", self.fork, "--to", self.tested,
                          "--name-only"]).splitlines()
        self.light = w.checks and w.host and not w.full and comment_only(self.fork, self.tested)
        self.miri_touched = self.touches(self.changed, MIRI_PATHS)
        if w.land and self.miri_touched and not (w.miri or w.skip_miri or self.light):
            raise Stop(USAGE_ERROR, "refused",
                       f"the branch touches what Miri covers ({' '.join(MIRI_PATHS)}).\n"
                       "Add the word 'miri', or 'skip-miri' only if the user said to land without Miri.")

    @staticmethod
    def touches(changed, paths):
        return any(c == p or c.startswith(p + "/") for c in changed for p in paths)

    def rebase(self, when, branch="@"):
        """Puts a landing branch on the current main if it is not there."""
        if rev(f"main & ::{branch}"):
            return
        others = output(["jj", "--ignore-working-copy", "log", "--no-graph", "-r",
                         f"(main..{branch}):: & working_copies() ~ @", "-T", 'working_copies ++ "\\n"']).split()
        say(f"landing-gate: main has moved; rebasing the branch onto it (jj rebase -b {branch} -d main)")
        output(["jj", "rebase", "-b", branch, "-d", "main"])
        self.record["rebased"] = True
        if others:
            self.note(f"workspaces stacked on it were rebased too: {' '.join(others)} (there: jj workspace update-stale)")
        if rev(f"main..{branch} & conflicts()"):
            refuse("the rebase onto main left conflicts (jj log -r 'main..@ & conflicts()'). The branch is on\n"
                   "main now: resolve them, starting at the first conflicted commit, and run the gate again.")
        self.note(f"the branch was rebased onto the current main {when}")

    def refuse_code(self, start, end):
        paths = sorted(set(not_docs(start, end)))
        if paths:
            refuse("'docs-land' lands documentation only (regular *.md files, *.txt outside\n"
                   "crates/ fw/ web/ data/ .config/); the branch also changes:\n"
                   + "".join(f"  {p}\n" for p in paths)
                   + "Land it with 'scripts/landing-gate.sh land' (plus the words for what it touches).")

    def check_inodes(self):
        tmp = tempfile.gettempdir()
        st = os.statvfs(tmp)
        # A file system without a fixed number of inodes reports 0.
        if st.f_files and st.f_favail < MIN_INODES:
            raise Stop(FAILED, "failed",
                       f"{tmp} has {st.f_favail} free inodes of {st.f_files}; the checks need {MIN_INODES}. Nothing was run.\n"
                       f"Remove what fills it (ls {tmp} | sed 's/[0-9].*//' | sort | uniq -c | sort -n), then run the gate again.")

    def select(self):
        w = self.words
        if self.light:
            self.note("only comments changed: static checks, fw-config and the everyday tests; "
                      "no slow tests, serial step, firmware or Miri ('full' runs what the words name)")
        else:
            if not w.fw and self.touches(self.changed, ["fw"]):
                self.note("the branch touches fw/ and 'fw' was not given; add it if the change touches what fw/ builds")
            if not w.web and self.touches(self.changed, ["web", "crates/kiseki-api", "crates/kiseki-telemetry"]):
                self.note("the branch touches web/, kiseki-api or kiseki-telemetry and 'web' was not given")
        # check-host.sh asks the filter again: same revisions, same answer.
        # A validation run keeps a KISEKI_AFFECTED_REV of the caller's.
        if w.land or not os.environ.get("KISEKI_AFFECTED_REV"):
            os.environ["KISEKI_AFFECTED_REV"] = self.fork
        else:
            # The caller's `@` is not the gate workspace's.
            given = rev(os.environ["KISEKI_AFFECTED_REV"])
            if len(given) != 1:
                raise Stop(USAGE_ERROR, "usage", f"KISEKI_AFFECTED_REV must name one revision, not {len(given)}")
            os.environ["KISEKI_AFFECTED_REV"] = given[0]
        os.environ["KISEKI_AFFECTED_TO"] = self.tested
        r = subprocess.run([TREE / "scripts/affected-filter.sh"], cwd=TREE, capture_output=True, text=True)
        self.selection, self.why = r.stdout.strip(), r.stderr.splitlines()
        if not w.land and w.host and self.selection == "none":
            self.note("the branch changes documentation only; 'no-host no-fw-config' would skip those parts")

    # --- The checks
    def stages(self):
        """The first two stages' parts."""
        w, sh = self.words, TREE / "scripts"
        side = min(19, nice_level(w) + 10) - nice_level(w)
        static, tests = [], []
        if w.host:
            static.append(Part("host lint", [sh / "check-host.sh", "lint"]))
            if self.touches(self.changed, ["scripts"]):
                static.append(Part("gate self-test", [sh / "test_landing_gate.py"]))
        if w.fw or (self.light and self.touches(self.changed, ["fw"])):
            static.append(Part("fw lint", [sh / "check-fw.sh", "lint"]))
        if w.web:
            # The web tests are short and have time limits of their own:
            # not next to the host tests.
            static.append(Part("web", [sh / "check-web.sh", "lint"], [sh / "check-web.sh", "tests"]))
        if w.fw_config:
            static.append(Part("fw-config", [sh / "check-fw-config.sh"]))
        if w.host:
            gate = (w.land or w.full) and not self.light
            select = w.select or self.light
            cmd = [sh / "check-host.sh", "tests", *["gate"] * gate, *["affected"] * select]
            tests.append(Part("host tests", cmd))
            kind = "cargo test-gate" if gate else "cargo test-quick"
            what = {"": "every test", "none": "none (documentation only; no doc-tests either)"}.get(
                self.selection, self.selection + "; doc-tests in full")
            self.tests_line = f"{kind}, selected by change: {what}" if select else f"{kind}, every test"
        if w.fw and not self.light:
            tests.append(Part("fw tests", [sh / "check-fw.sh", "tests"], nice=side))
            tests.append(Part("fw images", [sh / "check-fw.sh", "images", *["full"] * (w.fw == "full")], nice=side))
        if w.miri and not self.light:
            tests.append(Part("miri fw-support", [sh / "check-miri.sh", "fw-support"], nice=side))
            tests.append(Part("miri host crates", [sh / "check-miri.sh", "host"], nice=side))
        return static, tests

    def serial_part(self):
        """The serial step, or None with the reason in serial_line."""
        w = self.words
        if self.light or not (w.land or w.full):
            return None
        cmd = ["timeout", STEP_TIMEOUT, "cargo", "test-realtime"]
        if not w.select or not self.selection:
            self.serial_line = "every test of the serial step"
        elif self.selection == "none":
            self.serial_line = "skipped: documentation only"
            return None
        else:
            # The test binaries are built by now. A failing list runs the step.
            with tempfile.TemporaryFile("w+") as listed:
                p = subprocess.Popen(["timeout", str(STEP_TIMEOUT), "cargo", "nextest", "list", "--workspace",
                                      "--profile", "realtime", "-E", self.selection, "--message-format", "oneline"],
                                     cwd=TREE, stdin=subprocess.DEVNULL, stdout=listed, stderr=subprocess.DEVNULL,
                                     start_new_session=True)
                try:
                    while p.poll() is None:
                        pause(0.2)
                finally:
                    if p.poll() is None:
                        end_sessions({p.pid})
                        p.wait()
                listed.seek(0)
                n = listed.read().count("\n") if p.returncode == 0 else "unknown"
            if n == 0:
                self.serial_line = "skipped: the selection holds none of its tests"
                return None
            self.serial_line = f"the selection's tests of the serial step ({n})"
            cmd += ["-E", self.selection]
        return Part("serial step", cmd)

    def wait_for_quiet(self):
        """Its tests have wall-clock bounds, and cargo runs outside the gate
        do not take the lock."""
        t = time.monotonic()
        share = busy_share(2 if QUIET_LIMIT else 0.1)
        while share > QUIET_SHARE and time.monotonic() - t < QUIET_LIMIT:
            pause(3)
            share = busy_share()
        waited = time.monotonic() - t
        self.record["serial"] = {"waited_s": round(waited), "busy": round(share, 2)}
        if waited > 10:
            self.note(f"the serial step waited {fmt_secs(waited)} for a quiet machine; it started at {share:.0%} CPU use")

    def run_parts(self, parts):
        if not parts:
            return
        self.parts += parts
        say(f"\n==> {time.strftime('%T')} running: {', '.join(p.name for p in parts)}\n"
            f"    (output so far: {self.log_dir}/)")
        try:
            for p in parts:
                p.start(self.log_dir)
            running = list(parts)
            while running:
                pause(0.2)
                for p in [p for p in running if not p.poll()]:
                    running.remove(p)
                    say(f"\n==> {p.name}: {p.result} ({fmt_secs(p.seconds)}); its output:")
                    with open(p.log, "rb") as f:
                        while chunk := f.read(1 << 20):
                            emit(chunk)
                    if p.result == "FAILED":
                        raise Stop(FAILED, "failed", f"{p.name} failed.")
        finally:
            Part.stop(parts)

    def checks(self):
        static, tests = self.stages()
        self.run_parts(static)
        self.run_parts(tests)
        serial = self.serial_part()
        if serial:
            self.wait_for_quiet()
            self.run_parts([serial])
        changed = tree_changes(self.tested)
        if changed:
            raise Stop(FAILED, "failed", "a check changed the files under test, so the others may have seen something else:\n"
                       + "\n".join(f"  {c}" for c in changed[:20]))

    # --- Landing
    def finish_landing(self):
        """Moves main to the tested commit. Only a docs-land can have moved
        it meanwhile; the branch then goes on top of that documentation."""
        with take_main_lock():
            snapshot()
            tested = self.tested
            rewritten = "the tested commit was rewritten or abandoned during the run. Run the gate again."
            # Work added on top of it since is not landed and does no harm,
            # nor does a working copy that has gone elsewhere.
            if rev(tested, "hidden") != ["false"]:
                raise Stop(NOT_READY, "changed", rewritten)
            # The branch was on main when the checks began, so fork was main.
            if rev("main") != [self.fork]:
                if not rev(f"{self.fork} & ::main") or not_docs(self.fork, "main", TREE):
                    refuse("main moved during the run, by more than documentation (a landing without the gate?).\n"
                           "Run the gate again.")
                branch = f"change_id({rev(tested, 'change_id')[0]})"
                if len(rev(branch)) != 1:
                    raise Stop(NOT_READY, "changed", "the change that was tested is divergent now (jj log): several commits have its id.\n"
                               "Abandon the ones that are not wanted and run the gate again.")
                self.rebase("at its end: documentation had landed meanwhile", branch)
                now = rev(branch)
                if len(now) != 1:
                    raise Stop(NOT_READY, "changed", rewritten)
                if not_docs(tested, now[0], TREE):
                    refuse("after the rebase onto that documentation the code is not what was checked. Run the gate again.")
                tested = now[0]
            self.move_main(tested)

    def move_main(self, tested):
        """With MAIN_LOCK held. The caller looked at this very commit: `@-`
        read again here could be one that nobody checked."""
        # jj moves a bookmark sideways without a word: main would lose commits.
        if not rev(f"main & ::{tested}"):
            refuse("main moved at this moment and the branch does not contain it. Run the gate again.")
        # From here on the outcome must be reported as it is.
        ignore_signals()
        output(["jj", "bookmark", "set", "main", "-r", tested])
        self.record["landed"] = tested[:12]
        say(f"\nlanded: main is now {tested[:12]}. Now delete the bookmark (jj bookmark delete <name>), forget the\n"
            "workspace (jj workspace forget <name>) and remove its directory.")

    def docs_land(self):
        with take_main_lock():
            self.ready()
            # Before the branch is touched, then the very commit that lands.
            self.refuse_code(self.fork, "@")
            self.rebase("first")
            tested = rev("@-")[0]
            self.refuse_code(f"heads(::{tested} & ::main)", tested)
            self.move_main(tested)

    def execute(self):
        w = self.words
        if w.docs_land:
            self.docs_land()
            return
        self.ready()
        if not w.checks:
            say("landing-gate: no part is asked for; no checks run")
            return
        waiting = time.monotonic()
        self.lock = take_lock(w.land)
        self.locked = time.monotonic()
        self.record["wait_s"] = round(self.locked - waiting)
        INFO.write_text(f"pid {os.getpid()}, started {time.strftime('%F %T')}, workspace {ROOT}, "
                        f"words: {' '.join(w.given) or '(none)'}\n")
        # It shares the lock: a run killed with SIGKILL keeps it until its
        # parts have ended.
        Part.watcher = subprocess.Popen([sys.executable, __file__, "--watch"], stdin=subprocess.PIPE, text=True,
                                        stdout=subprocess.DEVNULL, start_new_session=True,
                                        pass_fds=[self.lock.fileno()])
        if w.land:
            snapshot()
            self.rebase("at the start of this run")
        self.ready()
        self.check_inodes()
        claim_tree()
        self.record["cache_gb"] = trim_caches(cache_limit())
        prepare_tree(self.tested)
        say(f"landing-gate: the checks run in {TREE}, on {self.record['change']} {self.record['commit']}; this workspace is free")
        self.log_dir.mkdir(parents=True, exist_ok=True)
        self.record["load_start"] = os.getloadavg()[0]
        self.select()
        self.checks()
        if w.land:
            self.finish_landing()

    # --- The end
    def summary(self):
        w = self.words
        say("\nlanding-gate durations (parts of a stage run side by side):")
        for p in self.parts:
            say(f"  {fmt_secs(p.seconds):>10}  {p.name}" + ("" if p.result == "passed" else f" ({p.result})"))
        say(f"  {fmt_secs(time.monotonic() - self.locked):>10}  total")
        if self.record.get("wait_s"):
            say(f"  {fmt_secs(self.record['wait_s']):>10}  waiting for the lock before that")
        say(f"  mode: {self.record['mode']}{', full' if w.full else ''}{', comments only' if self.light else ''}")
        if self.tests_line:
            say(f"  tests: {self.tests_line}")
            for line in self.why if w.select or self.light else []:
                say(f"    {line}")
        if self.serial_line:
            say(f"  serial step: {self.serial_line}")
        for n in self.notes:
            say(f"  note: {n}")
        left_out = [x for x in w.given if x in ("no-host", "no-fw-config")]
        if left_out:
            say(f"  skipped: {', '.join(left_out)}")
        if w.checks and not (w.miri and not self.light):
            say("  Miri: " + ("skipped (skip-miri)" if w.skip_miri else
                              "not run (only comments changed)" if self.light else
                              "not run (the branch touches what it covers: the landing gate needs 'miri')"
                              if self.miri_touched else "not run (the branch does not touch what it covers)"))

    def save(self, outcome, code, reason=""):
        r = self.record
        r.update(outcome=outcome, exit=code, total_s=round(time.monotonic() - self.locked))
        if reason:
            r["reason"] = reason.split("\n", 1)[0]
        failures = [f for p in self.parts if p.result == "FAILED" for f in p.failures()]
        if failures:
            r["failures"] = failures[:50]
        if self.parts:
            r["parts"] = [{"name": p.name, "at_s": round(p.begun - self.locked) if p.begun else None,
                           "s": round(p.seconds), "result": p.result} for p in self.parts]
            r["log"] = str(self.log_dir)
            r["load_end"] = os.getloadavg()[0]
            r["comments_only"] = self.light
            r["selection"] = self.selection or "every test"
        try:
            if "commit" not in r:
                r["change"], r["commit"] = rev(TESTED, 'change_id.short() ++ " " ++ commit_id.short()')[:2]
            STATE.mkdir(parents=True, exist_ok=True)
            with open(STATE / "gate-runs.jsonl", "a") as f:
                f.write(json.dumps(r) + "\n")
            for old in sorted((STATE / "gate-runs").glob("*"))[:-KEEP_LOGS]:
                shutil.rmtree(old, ignore_errors=True)
        except (OSError, ValueError, subprocess.CalledProcessError) as e:
            say(f"landing-gate: the run's record could not be written: {e}")
        return failures


def nice_level(words):
    """A landing runs at normal priority, other runs at KISEKI_CHECK_NICE
    (docs/development.md "Test speed")."""
    if words.land:
        return 0
    v = os.environ.get("KISEKI_CHECK_NICE", "10")
    if not v.isdigit() or int(v) > 19:
        Words.bad(f"KISEKI_CHECK_NICE must be an integer from 0 (no nice) to 19, not '{v}'")
    return int(v)


def main(args):
    if args == ["--watch"]:
        watch()
        return 0
    if any(a in ("-h", "--help", "help") for a in args):
        print(USAGE, end="")
        return 0
    try:
        words = Words(args)
        os.nice(nice_level(words))
        cache_limit()
    except Stop as e:
        print(f"landing-gate: {e}", file=sys.stderr)
        return e.code
    # The check scripts do not nice themselves again (checks-lib.sh).
    os.environ["KISEKI_CHECK_NICED"] = "1"

    def on_signal(*_):
        global signalled
        signalled = True

    for s in SIGNALS:
        signal.signal(s, on_signal)
    run = Run(words)
    try:
        run.execute()
        outcome, code, message = "passed", 0, ""
    except Stop as e:
        outcome, code, message = e.outcome, e.code, str(e)
    except Interrupted:
        outcome, code, message = "interrupted", INTERRUPTED, "interrupted by a signal"
    except subprocess.CalledProcessError as e:
        outcome, code = "failed", FAILED
        message = f"{' '.join(map(str, e.cmd))}: exit {e.returncode}\n{e.stdout or ''}{e.stderr or ''}"
    except OSError as e:
        # A full disk, or this workspace was removed during the run.
        outcome, code, message = "failed", FAILED, f"{type(e).__name__}: {e}"
    ignore_signals()
    global signalled
    signalled = False
    failures = run.save(outcome, code, message)
    if run.parts:
        run.summary()
    total = fmt_secs(time.monotonic() - run.locked)
    if code == 0:
        what = "landing gate PASSED" if words.landing else "validation PASSED"
        tail = "" if words.landing else " (not landed: only 'land' and 'docs-land' move main)"
        say(f"\n==> {what} in {total} on {run.record.get('landed') or run.record.get('commit')}{tail}")
    else:
        for f in failures[:20]:
            say(f"  failed: {f}")
        if len(failures) > 20:
            say(f"  ... and {len(failures) - 20} more")
        moved = " main was not moved." if words.landing else ""
        say(f"\nlanding-gate: {message}\nlanding-gate: {outcome.upper()} after {total}, exit {code}.{moved}")
        if run.parts:
            say(f"The whole output: {run.log_dir}/")
    if run.lock:
        INFO.unlink(missing_ok=True)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
