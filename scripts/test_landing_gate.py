#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""The gate runner's own tests (the gate runs them when scripts/ changed): the words,
the comment scanner, and whole runs in a small jj repository whose check
scripts are stand-ins. Usage: scripts/test_landing_gate.py [TEST...]
"""

import fcntl
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import landing_gate as gate
from comment_only import same_code


class CommentOnly(unittest.TestCase):
    def same(self, path, old, new):
        self.assertTrue(same_code(path, old, new), (old, new))

    def differs(self, path, old, new):
        self.assertFalse(same_code(path, old, new), (old, new))

    def test_rust_comments(self):
        self.same("a.rs", "fn a() {} // x", "fn a() {}")
        self.same("a.rs", "a\n// one\nb", "a\n/* two /* nested */ */ b")
        self.same("a.rs", "/// old\nfn a() {}", "/// new\n/// longer\nfn a() {}")
        self.same("a.rs", "//! old\n\nuse b;", "//! new\nuse b;")
        self.same("a.rs", "//// not a doc\nb", "b")

    def test_rust_code(self):
        self.differs("a.rs", "let a = 1;", "let a = 2;")
        self.differs("a.rs", "ab", "a b")
        # Added or removed doc comments are not a comment-only change.
        self.differs("a.rs", "/// doc\nfn a() {}", "fn a() {}")
        self.differs("a.rs", "a // x\nb", "a // x b")
        self.differs("a.rs", "#[cfg(x)] a", "// #[cfg(x)]\na")

    def test_rust_literals_are_no_comments(self):
        self.differs("a.rs", 'f("http://a")', 'f("http://b")')
        self.differs("a.rs", 'f("a  b")', 'f("a b")')
        self.differs("a.rs", r'f("\" // a")', r'f("\" // b")')
        self.differs("a.rs", 'f(r#"" // a"#)', 'f(r#"" // b"#)')
        self.differs("a.rs", 'f(br"\\", "// a")', 'f(br"\\", "// b")')
        self.differs("a.rs", """f('"', "// a")""", """f('"', "// b")""")
        self.differs("a.rs", r"""f('\'', "// a")""", r"""f('\'', "// b")""")
        self.same("a.rs", "fn f<'a>(x: &'a str) {} // y", "fn f<'a>(x: &'a str) {}")
        self.differs("a.rs", """f::<'a>("// a")""", """f::<'a>("// b")""")

    def test_rust_doc_comments_of_two_kinds(self):
        self.differs("a.rs", "/// a\nfn a() {}", "//! a\nfn a() {}")
        self.differs("a.rs", "//! a\n/// b\nfn a() {}", "/// b\nfn a() {}")
        self.same("a.rs", "//! a\n\n/// b\nfn a() {}", "//! c\n/// d\nfn a() {}")

    def test_text_that_cannot_be_scanned(self):
        self.differs("a.rs", 'f("a', 'f("a')
        self.differs("a.rs", "/* a", "/* a")
        self.differs("a.slint", '"\\{x("a")}" // a', '"\\{x("a")}" // b')
        self.differs("a.sh", "a # b", "a")

    def test_kdl_and_slint_line_ends(self):
        self.differs("a.kdl", "fan 1 \\\n limit", "fan 1 \\\n // why\n limit")
        for end in "\r\v\f\x85\u2028\u2029":
            for f in ("a.kdl", "a.slint"):
                self.differs(f, f"a 1 // x{end}b 2", f"a 1 // x{end}b 3")
        self.same("a.kdl", "a 1 // x\r\nb 2\r\n", "a 1\r\nb 2\r\n")
        self.same("a.kdl", 'a "\\n" // x\n', 'a "\\n"\n')

    def test_other_formats(self):
        self.same("a.kdl", 'a "x" // y\n', 'a "x"\n')
        self.differs("a.kdl", 'a "x"\n', '/-a "x"\n')
        self.differs("a.kdl", 'a #"" // a"#\n', 'a #"" // b"#\n')
        self.differs("a.kdl", 'a """\n " // a\n """\n', 'a """\n " // b\n """\n')
        self.same("a.slint", "a { /* x */ }", "a { }")
        self.same("a.toml", "a = 1 # x", "# y\na = 1")
        self.differs("a.toml", 'a = "# x"', 'a = "# y"')
        self.differs("a.toml", "a = true", "a = 1")
        self.differs("a.toml", "a = 1", "a = 1.0")

    def test_a_kdl_node_ends_with_its_line(self):
        self.differs("a.kdl", "fan 1\nlimit 2\n", "fan 1 limit 2\n")
        self.differs("a.kdl", "fan 1 // x\nlimit 2\n", "fan 1 /* x */ limit 2\n")
        self.same("a.kdl", "fan 1 // x\n// y\n\nlimit 2\n", "fan 1\nlimit 2\n")
        self.same("a.kdl", "fan /* a\nb */ 1\n", "fan 1\n")


class WordsTest(unittest.TestCase):
    def test_refusals(self):
        for words in ["nosuch", "land no-host", "land no-fw-config", "docs-land fw", "miri skip-miri",
                      "full affected", "no-host affected", "no-host full", "host no-host"]:
            with self.subTest(words), self.assertRaises(gate.Stop) as e:
                gate.Words(words.split())
            self.assertEqual(e.exception.code, gate.USAGE_ERROR)

    def test_defaults(self):
        w = gate.Words([])
        self.assertTrue(w.host and w.fw_config and w.checks)
        self.assertFalse(w.fw or w.web or w.miri or w.select or w.landing)
        w = gate.Words(["all", "land", "skip-miri"])
        self.assertTrue(w.fw == "normal" and w.web and not w.miri and w.select)
        self.assertFalse(gate.Words(["no-host", "no-fw-config"]).checks)


class Inodes(unittest.TestCase):
    def test_too_few(self):
        for free, refused in [(gate.MIN_INODES - 1, True), (gate.MIN_INODES, False)]:
            st = mock.Mock(f_files=1_000_000, f_favail=free)
            with mock.patch.object(gate.os, "statvfs", return_value=st):
                try:
                    gate.Run.check_inodes(None)
                    self.assertFalse(refused)
                except gate.Stop:
                    self.assertTrue(refused)


# Stands in for every check script and for cargo: notes that it ran, then
# does what the file `do/<name>` (or `do/<name>-<first word>`) says.
STUB = """#!/bin/sh
name=$(basename "$0" .sh)
[ "$name" != cargo ] || [ "$1" != nextest ] || {
    [ ! -e "$DO/cargo-nextest" ] || . "$DO/cargo-nextest"
    echo a test
    exit 0
}
echo "$name $*" >>"$RAN"
for f in "$DO/$name" "$DO/$name-$1"; do
    [ ! -e "$f" ] || . "$f"
done
"""


class WholeRuns(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="gate-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.repo, self.do, self.ran = self.tmp / "repo", self.tmp / "do", self.tmp / "ran"
        self.tree = self.tmp / "repo-ws-gate"
        for d in (self.repo / "scripts", self.repo / "crates/x/src", self.do, self.tmp / "bin"):
            d.mkdir(parents=True)
        self.ran.touch()
        # jj, with something of another process after the n-th command that
        # has a given word (after_jj).
        real = shutil.which("jj")
        (self.tmp / "bin/jj").write_text(f"""#!/bin/sh
{real} "$@"; rc=$?
if [ -e "$DO/jj-word" ]; then
    case " $* " in *" $(cat "$DO/jj-word") "*)
        rm "$DO/jj-word"; PATH="${{PATH#*:}}" sh "$DO/jj-then" >"$DO/jj-out" 2>&1
        touch "$DO/jj-done" ;;
    esac
fi
exit $rc
""")
        (self.tmp / "bin/jj").chmod(0o755)
        (self.tmp / "jj.toml").write_text('user.name = "t"\nuser.email = "t@example.com"\n')
        self.env = {**os.environ, "JJ_CONFIG": str(self.tmp / "jj.toml"), "RAN": str(self.ran), "DO": str(self.do),
                    "KISEKI_GATE_LOCK_DIR": str(self.tmp), "XDG_STATE_HOME": str(self.tmp / "state"),
                    "KISEKI_CHECK_NICE": "0", "KISEKI_GATE_QUIET_LIMIT": "0", "PATH": f"{self.tmp / 'bin'}:{os.environ['PATH']}"}
        for v in ("KISEKI_AFFECTED_REV", "KISEKI_AFFECTED_TO", "KISEKI_GATE_CACHE_GB"):
            self.env.pop(v, None)
        for f in ("landing-gate.sh", "landing_gate.py", "comment_only.py", "affected-filter.sh"):
            shutil.copy(HERE / f, self.repo / "scripts")
        for f in ("scripts/check-host.sh", "scripts/check-fw-config.sh", "scripts/check-fw.sh",
                  "scripts/check-web.sh", "scripts/check-miri.sh", "../bin/cargo"):
            p = self.repo / f
            p.write_text(STUB)
            p.chmod(0o755)
        (self.repo / "crates/x/Cargo.toml").write_text('[package]\nname = "x"\n')
        self.code("fn a() {} // one\n")
        (self.repo / "README.md").write_text("one\n")
        (self.repo / ".gitignore").write_text("__pycache__\ntarget\nnode_modules\n")
        self.jj("git", "init", "--colocate", ".")
        self.jj("commit", "-m", "base")
        self.jj("bookmark", "create", "main", "-r", "@-")

    def jj(self, *args):
        return subprocess.run(["jj", *args], cwd=self.repo, env=self.env, check=True, capture_output=True, text=True).stdout

    def code(self, text):
        (self.repo / "crates/x/src/lib.rs").write_text(text)

    def after_jj(self, word, script):
        (self.do / "jj-then").write_text(script)
        (self.do / "jj-word").write_text(word)

    def other_workspace(self, **files):
        """A script with which another workspace commits these files on main
        and moves main there."""
        ws = self.tmp / "other"
        self.jj("workspace", "add", "--name", "other", "-r", "main", str(ws))
        write = "".join(f"echo two >{f.replace('_', '.')}\n" for f in files)
        return f"cd {ws} && {write} jj commit -m other && jj bookmark set main -r @-\n"

    def in_main(self, description):
        return bool(self.jj("log", "--no-graph", "-r", f'::main & description(substring:"{description}")'))

    def commit(self, name="change", code=None, **files):
        if code:
            self.code(code)
        for f, text in files.items():
            (self.repo / f"{f}.md").write_text(text)
        self.jj("commit", "-m", name)

    def move_main(self, **files):
        """Another branch lands: a commit on main beside this one."""
        self.jj("new", "main")
        self.commit("other", **files)
        self.jj("bookmark", "set", "main", "-r", "@-")
        self.jj("new", 'description(substring:"change") & heads(all() ~ empty())')

    def start(self, *words):
        return subprocess.Popen([self.repo / "scripts/landing-gate.sh", *words], cwd=self.repo, env=self.env,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def gate(self, *words, code=0):
        p = self.start(*words)
        out = p.communicate(timeout=60)[0]
        self.assertEqual(p.returncode, code, out)
        return out

    def wait_for(self, what):
        for _ in range(300):
            if what():
                return
            time.sleep(0.1)
        self.fail("waited 30 s")

    def runs(self):
        return self.ran.read_text().splitlines()

    def records(self):
        return [json.loads(x) for x in (self.tmp / "state/kiseki/gate-runs.jsonl").read_text().splitlines()]

    def main_is(self, description):
        self.assertEqual(self.jj("log", "--no-graph", "-r", "main", "-T", "description.first_line()"), description)

    def test_land(self):
        self.commit(code="fn b() {}\n")
        self.gate("land", "fw", "web", "miri")
        self.main_is("change")
        self.assertCountEqual(self.runs(), [
            "check-host lint", "check-fw lint", "check-web lint", "check-web tests", "check-fw-config ",
            "check-host tests gate affected", "check-fw tests", "check-fw images", "check-miri fw-support",
            "check-miri host", "cargo test-realtime -E rdeps(=x)"])
        self.assertEqual(self.runs()[-1], "cargo test-realtime -E rdeps(=x)")
        r = self.records()[0]
        self.assertEqual((r["outcome"], r["mode"], r["words"]), ("passed", "land", ["land", "fw", "web", "miri"]))
        self.assertEqual({p["result"] for p in r["parts"]}, {"passed"})
        self.assertEqual(r["landed"][:12], r["commit"][:12])

    def test_validation_moves_nothing(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        self.main_is("base")
        self.assertIn("check-host tests affected", self.runs())
        self.assertFalse([r for r in self.runs() if r.startswith("cargo")])

    def test_a_failure_stops_the_other_parts_and_is_recorded(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(
            "sleep 1; echo '        FAIL [   0.1s] (1/2) x::y a_test'; echo 'FAILED: cargo test-gate'; exit 1\n")
        # As in the real scripts: a command in a process group of its own.
        (self.do / "check-fw-tests").write_text(f"timeout 50 sh -c 'sleep 49; touch {self.tmp}/survived'\n")
        t = time.monotonic()
        out = self.gate("land", "fw", code=1)
        self.assertLess(time.monotonic() - t, 25)
        self.main_is("base")
        self.assertIn("failed: x::y a_test", out)
        r = self.records()[0]
        self.assertEqual((r["outcome"], r["failures"]), ("failed", ["x::y a_test", "cargo test-gate"]))
        self.assertEqual({p["name"]: p["result"] for p in r["parts"]}["fw tests"], "stopped")
        left = subprocess.run(["pgrep", "-f", f"{self.tmp}/survived"], capture_output=True, text=True).stdout
        self.assertEqual(left, "")

    def test_parts_are_stopped_together(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text("sleep 2; exit 1\n")
        for f in ("check-fw-tests", "check-miri-fw-support", "check-miri-host"):
            (self.do / f).write_text("trap '' TERM; for i in $(seq 60); do sleep 1; done\n")
        t = time.monotonic()
        self.gate("land", "fw", "miri", code=1)
        self.assertLess(time.monotonic() - t, 25)

    def test_a_killed_gate_takes_its_parts_along(self):
        self.commit(code="fn b() {}\n")
        mark = f"{self.tmp}/survived"
        (self.do / "check-host-tests").write_text(f"timeout 50 sh -c 'sleep 49; touch {mark}'\n")
        p = self.start("land")
        self.wait_for(lambda: subprocess.run(["pgrep", "-f", mark], capture_output=True).returncode == 0)
        p.kill()
        p.communicate()
        self.wait_for(lambda: subprocess.run(["pgrep", "-f", mark], capture_output=True).returncode == 1)
        with open(self.tmp / gate.LOCK.name) as f:
            self.wait_for(lambda: gate.try_lock(f))

    def test_a_killed_gate_keeps_the_lock_until_its_parts_are_gone(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text("trap '' TERM; for i in $(seq 40); do sleep 1; done\n")
        p = self.start("land")
        self.wait_for(lambda: "check-host tests gate affected" in self.runs())
        time.sleep(1)
        p.kill()
        p.wait()
        with open(self.tmp / gate.LOCK.name) as f:
            time.sleep(2)
            self.assertFalse(gate.try_lock(f))
            self.wait_for(lambda: gate.try_lock(f))
        p.communicate()

    def test_too_few_inodes_run_nothing(self):
        if not os.statvfs(tempfile.gettempdir()).f_files:
            self.skipTest("the file system has no fixed number of inodes")
        p = self.repo / "scripts/landing_gate.py"
        s = p.read_text()
        self.assertEqual(s.count("\nMIN_INODES = "), 1)
        p.write_text(s.replace("\nMIN_INODES = ", "\nMIN_INODES = 10**18 + "))
        self.commit()
        self.assertIn("free inodes", self.gate("land", code=1))
        self.assertEqual(self.runs(), [])

    def test_a_static_failure_runs_no_test(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-lint").write_text("exit 1\n")
        self.gate(code=1)
        self.assertNotIn("check-host tests", self.runs())

    def test_the_branch_workspace_is_free_during_a_run(self):
        self.commit(code="fn b() {}\n")
        lib = self.repo / "crates/x/src/lib.rs"
        (self.do / "check-host-tests").write_text(
            f"echo 'fn c() {{}}' >{lib}; sleep 1; cp crates/x/src/lib.rs {self.do}/seen; pwd >{self.do}/where\n")
        self.gate("land")
        self.assertEqual((self.do / "seen").read_text(), "fn b() {}\n")
        self.assertEqual((self.do / "where").read_text().strip(), str(self.tree))
        self.main_is("change")
        self.assertEqual(lib.read_text(), "fn c() {}\n")

    def test_uncommitted_work_is_what_a_validation_checks(self):
        self.code("fn u() {}\n")
        (self.do / "check-host-tests").write_text(f"cp crates/x/src/lib.rs {self.do}/seen\n")
        self.gate("affected")
        self.assertEqual((self.do / "seen").read_text(), "fn u() {}\n")

    def test_a_check_that_changes_the_files_under_test_fails(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text("echo 'fn c() {}' >crates/x/src/lib.rs\n")
        self.assertIn("M crates/x/src/lib.rs", self.gate("land", code=1))
        self.main_is("base")
        # The next run starts from the right files.
        (self.do / "check-host-tests").write_text(f"cp crates/x/src/lib.rs {self.do}/seen\n")
        self.gate("land")
        self.assertEqual((self.do / "seen").read_text(), "fn b() {}\n")

    def test_what_stays_between_runs(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(
            "mkdir -p target/debug target/tmp crates/x/node_modules __pycache__; ln -s /etc __pycache__/link\n"
            "touch target/debug/built target/tmp/x crates/x/node_modules/y __pycache__/z\n")
        self.gate("land")
        same = (self.tree / "README.md").stat().st_mtime_ns
        was = (self.tree / "crates/x/src/lib.rs").stat().st_mtime_ns
        self.commit("next", code="fn n() {}\n")
        (self.do / "check-host-tests").write_text(f"find . -name .jj -prune -o ! -type d -print >{self.do}/seen\n")
        self.gate("land")
        seen = (self.do / "seen").read_text()
        self.assertIn("target/debug/built", seen)
        self.assertIn("node_modules/y", seen)
        self.assertNotIn("target/tmp/x", seen)
        self.assertNotIn("__pycache__", seen)
        self.assertTrue(Path("/etc/passwd").exists())
        # cargo goes by the time: only what differs is written.
        self.assertEqual((self.tree / "README.md").stat().st_mtime_ns, same)
        self.assertGreater((self.tree / "crates/x/src/lib.rs").stat().st_mtime_ns, was)

    def test_the_build_directories_are_bounded(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(
            "for c in kiseki-x serde; do mkdir -p target/debug/build/$c; head -c 3000000 /dev/zero >target/debug/build/$c/f; done\n")
        self.gate("land")
        (self.do / "check-host-tests").write_text(f"ls target/debug/build >{self.do}/seen || true\n")
        mb = 1 / 1024
        for limit, left in [(7 * mb, "kiseki-x\nserde\n"), (5 * mb, "serde\n"), (2 * mb, "")]:
            self.env["KISEKI_GATE_CACHE_GB"] = str(limit)
            self.gate("affected")
            self.assertEqual((self.do / "seen").read_text(), left)
        self.assertEqual(self.records()[-1]["cache_gb"], 0)

    def test_the_gates_workspace_is_made_again(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        shutil.rmtree(self.tree)
        self.gate("affected")
        shutil.rmtree(self.tree)
        self.tree.mkdir()
        (self.tree / "mine").touch()
        self.assertIn("something else", self.gate("affected", code=3))
        self.assertTrue((self.tree / "mine").exists())
        shutil.rmtree(self.tree)
        # Another commit that says the same is not touched.
        self.commit(gate.TREE_MARK, README="three\n")
        self.gate("affected")
        self.assertEqual(len(self.jj("log", "--no-graph", "-r", "description(substring:'landing gate: the files')",
                                     "-T", "'x\n'").split()), 2)

    def test_another_workspace_in_its_place_is_not_touched(self):
        self.commit(code="fn b() {}\n")
        self.jj("workspace", "add", "--name", "gate", "-r", "main", str(self.tree))
        (self.tree / "target").touch()
        (self.tree / "mine.rs").touch()
        self.assertIn("something else", self.gate("affected", code=3))
        self.assertTrue((self.tree / "target").exists())
        self.assertTrue((self.tree / "mine.rs").exists())

    def test_another_workspace_made_after_the_gates_was_removed(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        shutil.rmtree(self.tree)
        self.jj("workspace", "add", "--name", "gate", "-r", "main", str(self.tree))
        for f in ("target/kiseki", "mine.rs"):
            (self.tree / f).parent.mkdir(exist_ok=True)
            (self.tree / f).write_bytes(b"x" * 3_000_000)
        self.env["KISEKI_GATE_CACHE_GB"] = "0.001"
        self.assertIn("something else", self.gate("affected", code=3))
        for f in ("target/kiseki", "mine.rs"):
            self.assertTrue((self.tree / f).exists())

    def test_the_gates_name_used_elsewhere(self):
        self.commit(code="fn b() {}\n")
        ws = self.tmp / "elsewhere"
        self.jj("workspace", "add", "--name", "landing-gate", "-r", "main", "-m", "mine", str(ws))
        self.assertIn(str(ws), self.gate("affected", code=3))
        self.assertEqual(self.jj("log", "--no-graph", "-r", "landing-gate@", "-T", "description").strip(), "mine")

    def test_the_gates_commit_rewritten_from_elsewhere(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        self.jj("restore", "--from", "root()", "--into", "landing-gate@")
        self.commit("again", code="fn d() {}\n")
        (self.do / "check-host-tests").write_text(f"cp crates/x/src/lib.rs {self.do}/seen\n")
        self.gate("land")
        self.assertEqual((self.do / "seen").read_text(), "fn d() {}\n")

    def test_files_changed_while_they_are_made_ready(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        self.commit("two", code="fn c() {}\n")
        self.after_jj("restore", f"echo stray >{self.tree}/crates/x/src/lib.rs\n")
        self.assertIn("does not have the files", self.gate("land", code=3))
        self.main_is("base")

    def test_a_cache_that_is_a_link(self):
        self.commit(code="fn b() {}\n")
        away = self.tmp / "away"
        (away / "build/kiseki-x").mkdir(parents=True)
        (away / "build/kiseki-x/f").write_bytes(b"x" * 3_000_000)
        self.gate("affected")
        (self.tree / "target").symlink_to(away)
        (self.tree / "crates/x/target").mkdir()
        (self.tree / "crates/x/target/f").write_bytes(b"x" * 3_000_000)
        self.env["KISEKI_GATE_CACHE_GB"] = "0.001"
        self.gate("affected")
        self.assertTrue((away / "build/kiseki-x/f").exists())

    def test_a_broken_workspace_says_what_to_do(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        shutil.rmtree(self.tree / ".jj")
        (self.tree / ".jj").mkdir()
        self.assertIn(f"Remove the directory {self.tree}", self.gate("affected", code=3))
        shutil.rmtree(self.tree)
        self.gate("affected")

    def test_a_sparse_branch_workspace(self):
        self.commit(code="fn b() {}\n")
        self.jj("sparse", "set", "--clear", "--add", "scripts")
        (self.do / "check-host-tests").write_text("cat crates/x/src/lib.rs\n")
        self.gate("land")

    def test_leftovers_in_the_way(self):
        (self.repo / ".gitignore").write_text("__pycache__\ntarget\nnode_modules\ngen*\n")
        gone = self.repo / "crates/gone/Cargo.toml"
        gone.parent.mkdir()
        gone.touch()
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(
            "echo stale >gen.txt; mkdir -p gendir crates/gone/target crates/ghost target/tmp/locked/in web/target\n"
            "echo x >gendir/x; chmod 000 target/tmp/locked/in; chmod 500 target/tmp/locked\n")
        self.gate("affected")
        shutil.rmtree(gone.parent)
        (self.repo / ".gitignore").write_text("__pycache__\ntarget\nnode_modules\n")
        (self.repo / "gen.txt").write_text("right\n")
        (self.repo / "gendir").write_text("a file\n")
        self.commit("second")
        (self.do / "check-host-tests").write_text(
            f"cat gen.txt gendir >{self.do}/seen; ls crates >>{self.do}/seen; ls target/tmp && exit 1; true\n")
        self.gate("affected")
        self.assertEqual((self.do / "seen").read_text(), "right\na file\nx\n")

    def test_the_checks_and_the_selection_are_those_of_the_tested_commit(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(f"dirname $0 >{self.do}/seen; echo $KISEKI_AFFECTED_TO >>{self.do}/seen\n")
        tested = self.jj("log", "--no-graph", "-r", "@-", "-T", "commit_id")
        self.gate("land")
        self.assertEqual((self.do / "seen").read_text().split(), [str(self.tree / "scripts"), tested])

    def test_the_callers_revision_is_the_branchs(self):
        self.commit(code="fn b() {}\n")
        self.commit("two", README="z\n")
        self.env["KISEKI_AFFECTED_REV"] = "@--"
        self.assertIn("documentation only", self.gate("affected"))
        self.env["KISEKI_AFFECTED_REV"] = "none()"
        self.assertIn("one revision", self.gate("affected", code=2))

    def test_bad_limits(self):
        for v in ("60GB", "nan", "0"):
            self.env["KISEKI_GATE_CACHE_GB"] = v
            p = self.start("land")
            self.assertIn("KISEKI_GATE_CACHE_GB", p.communicate(timeout=20)[0])
            self.assertEqual(p.returncode, 2)

    def test_not_from_the_gates_own_workspace(self):
        self.commit(code="fn b() {}\n")
        self.gate("affected")
        repo, self.repo = self.repo, self.tree
        self.assertIn("own workspace", self.gate("affected", code=3))
        self.repo = repo

    def test_a_branch_rewritten_during_the_run_does_not_land(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(f"cd {self.repo} && jj describe -r @- -m amended\n")
        self.assertIn("rewritten", self.gate("land", code=3))
        self.main_is("base")

    def test_the_working_copy_may_go_elsewhere(self):
        self.commit(code="fn b() {}\n")
        self.jj("bookmark", "create", "br", "-r", "@-")
        out, code = self.moved_during_the_run({"README.md": "two\n"}, lambda: self.jj("new", "root()"), commit=False)
        self.assertEqual(code, 0, out)
        self.main_is("change")
        self.assertTrue(self.in_main("other"))

    def test_a_divergent_change_is_left_alone(self):
        def diverge():
            self.jj("describe", "-r", "@-", "-m", "one")
            self.jj("new", tested)

        self.commit(code="fn b() {}\n")
        tested = self.jj("log", "--no-graph", "-r", "@-", "-T", "commit_id")
        out, code = self.moved_during_the_run({"README.md": "two\n"}, diverge, commit=False)
        self.assertEqual(code, 3, out)
        self.assertIn("divergent", out)
        self.main_is("other")
        self.assertNotIn(tested, self.jj("log", "--no-graph", "-r", "::main", "-T", "commit_id"))

    def test_an_abandoned_commit_does_not_land(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(f"cd {self.repo} && jj abandon @-\n")
        self.assertIn("abandoned", self.gate("land", code=3))
        self.main_is("base")

    def test_the_branchs_scripts_do_not_decide_what_is_documentation(self):
        out, code = self.moved_during_the_run(
            {"crates/x/src/new.rs": "fn z() {}\n"},
            lambda: (self.repo / "scripts/affected-filter.sh").write_text("#!/bin/sh\n"))
        self.assertIn("by more than documentation", out)
        self.assertEqual(code, 3, out)
        self.main_is("other")

    def test_the_branchs_workspace_removed_during_the_run(self):
        self.commit(code="fn b() {}\n")
        ws = self.tmp / "branch"
        self.jj("workspace", "add", "--name", "branch", "-r", "@-", str(ws))
        (self.do / "check-host-tests").write_text(f"rm -r {ws}\n")
        repo, self.repo = self.repo, ws
        self.gate("land", code=1)
        self.repo = repo
        self.main_is("base")
        self.assertEqual(self.records()[-1]["outcome"], "failed")

    def test_work_added_on_top_during_the_run_does_not_land(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text(self.commit_code_script())
        self.gate("land")
        self.main_is("change")
        self.assertIn("untested", self.jj("log", "--no-graph", "-r", "@-"))

    def commit_code_script(self):
        return f"cd {self.repo} && echo 'fn c() {{}}' >crates/x/src/lib.rs && jj commit -m untested\n"

    def test_a_commit_after_the_last_look_does_not_land(self):
        self.commit(code="fn b() {}\n")
        # After the serial step, the first query for main is the one that
        # follows the last look at the working copy.
        (self.do / "cargo-test-realtime").write_text(
            f"printf %s \"cd {self.repo} && echo 'fn c() {{}}' >crates/x/src/lib.rs && jj commit -m untested\" >$DO/jj-then\n"
            "printf 'log --no-graph -r main -T' >$DO/jj-word\n")
        self.gate("land")
        self.assertTrue((self.do / "jj-done").exists())
        self.main_is("change")

    def test_a_commit_during_a_docs_land_does_not_land(self):
        self.commit(README="two\n")
        self.after_jj("main & ::@", self.commit_code_script())
        self.assertIn("lib.rs", self.gate("docs-land", code=3))
        self.main_is("base")

    def test_a_commit_during_the_last_rebase_does_not_land(self):
        out, code = self.moved_during_the_run({"README.md": "two\n"}, lambda: self.after_jj("rebase", self.commit_code_script()))
        self.assertEqual(code, 0, out)
        self.assertTrue((self.do / "jj-done").exists())
        self.main_is("change")

    def test_an_amend_during_the_last_rebase_does_not_land(self):
        out, code = self.moved_during_the_run({"README.md": "two\n"}, lambda: self.after_jj(
            "rebase", f"cd {self.repo} && echo 'fn c() {{}}' >crates/x/src/lib.rs && jj squash\n"))
        self.assertIn("not what was checked", out)
        self.assertEqual(code, 3, out)
        self.main_is("other")

    def test_a_signal_lets_jj_finish(self):
        self.commit(code="fn b() {}\n")
        self.move_main(OTHER="x")
        self.after_jj("rebase", "kill -TERM $(ps -o ppid= -p $PPID); sleep 2\n")
        self.gate("land", code=130)
        self.assertTrue((self.do / "jj-done").exists())
        self.assertEqual(self.runs(), [])
        self.main_is("other")

    def test_a_signal_while_tests_are_listed(self):
        self.commit(code="fn b() {}\n")
        (self.do / "cargo-nextest").write_text("kill -TERM $(cat $DO/pid); sleep 40\n")
        p = self.start("land")
        (self.do / "pid").write_text(str(p.pid))
        p.communicate(timeout=30)
        self.assertEqual(p.returncode, 130)
        self.main_is("base")

    def test_a_commit_while_waiting_for_the_main_lock_does_not_land(self):
        self.commit(code="fn b() {}\n")
        with open(self.tmp / gate.MAIN_LOCK.name, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            p = self.start("land")
            self.wait_for(lambda: any(r.startswith("cargo test-realtime") for r in self.runs()))
            time.sleep(3)
            self.commit("untested", code="fn c() {}\n")
        out = p.communicate(timeout=40)[0]
        self.assertEqual(p.returncode, 0, out)
        self.main_is("change")

    def test_documentation_that_lands_right_after_the_rebase_stays(self):
        self.commit(code="fn b() {}\n")
        self.move_main(OTHER="x")
        self.after_jj("rebase", self.other_workspace(NOTES_md=1))
        self.gate("land")
        self.main_is("change")
        self.assertTrue(self.in_main("other"))
        self.assertEqual((self.do / "jj-out").read_text().count("rror"), 0)
        self.assertIn("NOTES.md", self.jj("file", "list", "-r", "main"))

    def test_main_never_moves_sideways(self):
        # An old gate lands code between the checks of a docs-land and its
        # move of main.
        self.commit(README="two\n")
        self.after_jj("main & ::@", self.other_workspace(new_rs=1))
        self.assertIn("main moved", self.gate("docs-land", code=3))
        self.main_is("other")

    def test_a_signal_stops_everything(self):
        self.commit(code="fn b() {}\n")
        (self.do / "check-host-tests").write_text("sleep 50\n")
        p = self.start("land")
        self.wait_for(lambda: "check-host tests gate affected" in self.runs())
        p.send_signal(signal.SIGTERM)
        out = p.communicate(timeout=20)[0]
        self.assertEqual(p.returncode, 130, out)
        self.assertEqual(self.records()[0]["outcome"], "interrupted")
        self.main_is("base")

    def test_comments_only(self):
        self.commit(code="fn a() {} // two\n", README="two\n")
        out = self.gate("land", "fw", "miri")
        self.main_is("change")
        self.assertCountEqual(self.runs(), ["check-host lint", "check-fw lint", "check-fw-config ", "check-host tests affected"])
        self.assertIn("only comments changed", out)
        self.assertTrue(self.records()[0]["comments_only"])

    def test_full_overrides_comments_only(self):
        self.commit(code="fn a() {} // two\n")
        self.gate("full", "fw")
        self.assertIn("check-fw images", self.runs())
        self.assertIn("cargo test-realtime", self.runs())

    def test_a_branch_behind_main_is_rebased(self):
        self.commit(code="fn b() {}\n")
        self.move_main(OTHER="x")
        self.gate("land")
        self.main_is("change")
        self.assertEqual(self.jj("log", "--no-graph", "-r", "main-", "-T", "description.first_line()"), "other")
        self.assertTrue(self.records()[0]["rebased"])

    def test_a_rebase_with_a_conflict_is_refused(self):
        self.commit(code="fn b() {}\n")
        self.jj("workspace", "add", "--name", "stacked", "-r", "@-", str(self.tmp / "stacked"))
        self.move_main(code="fn c() {}\n")
        out = self.gate("land", code=3)
        self.assertIn("conflicts", out)
        self.assertIn("rebased too: stacked@", out)
        self.assertEqual(self.runs(), [])
        self.main_is("other")

    def test_two_parents_are_refused_at_once(self):
        self.commit(code="fn b() {}\n")
        change = self.jj("log", "--no-graph", "-r", "@-", "-T", "commit_id")
        self.jj("new", "main", "-m", "side")
        self.jj("new", change, "@")
        self.assertIn("several parents", self.gate("land", code=3))
        self.assertEqual(self.runs(), [])

    def test_an_output_that_cannot_be_written(self):
        self.commit(code="fn b() {}\n")
        with open("/dev/full", "w") as full:
            p = subprocess.run([self.repo / "scripts/landing-gate.sh", "land"], cwd=self.repo, env=self.env,
                               stdout=full, stderr=subprocess.DEVNULL, timeout=60)
        self.assertEqual(p.returncode, 0)
        self.main_is("change")
        self.assertEqual(len(self.records()), 1)

    def test_what_is_not_ready_is_refused_without_waiting(self):
        with open(self.tmp / gate.LOCK.name, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            self.assertIn("nothing to land", self.gate("land", code=3))
            self.code("fn b() {}\n")
            self.commit("change")
            self.code("fn c() {}\n")
            self.assertIn("empty working copy", self.gate("land", code=3))

    def test_miri_is_asked_for(self):
        p = self.repo / "crates/kiseki-proto/src"
        p.mkdir(parents=True)
        (p / "lib.rs").write_text("fn a() {}\n")
        self.commit()
        self.assertIn("Miri", self.gate("land", code=2))
        self.gate("land", "skip-miri")
        self.main_is("change")

    def test_no_checks_no_lock(self):
        with open(self.tmp / gate.LOCK.name, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            self.commit(README="two\n")
            self.gate("no-host", "no-fw-config")
            self.gate("docs-land")
        self.main_is("change")
        self.assertEqual(self.runs(), [])

    def test_docs_land_refuses_code(self):
        self.commit(code="fn a() {} // two\n", README="two\n")
        self.move_main(OTHER="x")
        before = self.jj("log", "--no-graph", "-r", "@-", "-T", "commit_id")
        out = self.gate("docs-land", code=3)
        self.assertIn("crates/x/src/lib.rs", out)
        self.assertNotIn("OTHER.md", out)
        self.main_is("other")
        # Refused before the branch was touched.
        self.assertEqual(self.jj("log", "--no-graph", "-r", "@-", "-T", "commit_id"), before)

    def test_workspaces_on_the_branch_are_named(self):
        self.commit(code="fn b() {}\n")
        self.jj("workspace", "add", "--name", "stacked", "-r", "@-", str(self.tmp / "stacked"))
        self.move_main(OTHER="x")
        self.assertRegex(self.gate("land"), "rebased too: stacked@")

    def test_comments_in_the_firmware_are_formatted(self):
        p = self.repo / "fw/a.rs"
        p.parent.mkdir()
        p.write_text("fn a() {} // one\n")
        self.commit()
        self.jj("bookmark", "set", "main", "-r", "@-")
        p.write_text("fn a() {} // two\n")
        self.commit()
        self.gate("land")
        self.assertCountEqual(self.runs(), ["check-host lint", "check-fw lint", "check-fw-config ",
                                            "check-host tests affected"])

    def test_a_reader_that_went_away(self):
        self.commit(code="fn b() {}\n")
        p = self.start("land")
        p.stdout.close()
        self.assertEqual(p.wait(timeout=60), 0)
        self.main_is("change")

    def moved_during_the_run(self, files, then=lambda: None, commit=True):
        if commit:
            self.commit(code="fn b() {}\n")
        ws = self.tmp / "other"
        self.jj("workspace", "add", "--name", "other", "-r", "main", str(ws))
        (self.do / "check-host-tests").write_text(f"while [ ! -e {self.tmp}/go ]; do sleep 0.1; done\n")
        p = self.start("land")
        self.wait_for(lambda: "check-host tests gate affected" in self.runs())
        repo, self.repo = self.repo, ws
        for f, text in files.items():
            (ws / f).write_text(text)
        self.commit("other")
        self.jj("bookmark", "set", "main", "-r", "@-")
        self.repo = repo
        then()
        (self.tmp / "go").touch()
        return p.communicate(timeout=40)[0], p.returncode

    def test_documentation_may_land_during_a_landing(self):
        out, code = self.moved_during_the_run({"README.md": "two\n"})
        self.assertEqual(code, 0, out)
        self.main_is("change")
        self.assertEqual(self.jj("log", "--no-graph", "-r", "main-", "-T", "description.first_line()"), "other")

    def test_code_may_not(self):
        out, code = self.moved_during_the_run({"crates/x/src/new.rs": "fn z() {}\n"})
        self.assertIn("by more than documentation", out)
        self.assertEqual(code, 3, out)
        self.main_is("other")

    def test_a_waiting_landing_goes_first(self):
        self.commit(code="fn b() {}\n")
        with open(self.tmp / gate.LOCK.name, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            first = self.start("affected")
            self.wait_for(lambda: first.stdout.readline().startswith("landing-gate:"))
            land = self.start("land")
            self.wait_for(lambda: list(self.tmp.glob("*.lock.land.*")))
        land.communicate(timeout=60)
        first.communicate(timeout=60)
        self.assertEqual([r["mode"] for r in self.records()], ["land", "validation"])
        self.assertEqual((land.returncode, first.returncode), (0, 0))


def run(test):
    result = unittest.TestResult()
    test.run(result)
    return test.id(), [text for _, text in result.failures + result.errors]


if __name__ == "__main__":
    # Side by side: they mostly wait for the gates they start.
    names = sys.argv[1:]
    load = unittest.defaultTestLoader.loadTestsFromTestCase
    tests = [t for c in (CommentOnly, WordsTest, Inodes, WholeRuns) for t in load(c)
             if not names or t._testMethodName in names]
    with ThreadPoolExecutor(8) as pool:
        results = list(pool.map(run, tests))
    for name, problems in results:
        for text in problems:
            print(f"FAIL: {name}\n{text}")
    failed = [n for n, p in results if p]
    print(f"test_landing_gate: {len(results)} tests, {len(failed)} failed")
    sys.exit(bool(failed) or not results)
