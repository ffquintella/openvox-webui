"""Tests of contrib/prune-puppet-reports against a temporary tree."""

import importlib.machinery
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "prune-puppet-reports")
loader = importlib.machinery.SourceFileLoader("prune_puppet_reports", SCRIPT)
spec = importlib.util.spec_from_loader("prune_puppet_reports", loader)
mod = importlib.util.module_from_spec(spec)
loader.exec_module(mod)

NOW = datetime(2026, 6, 15, 10, 30, tzinfo=timezone.utc)


def ts(days_ago):
    return (NOW - timedelta(days=days_ago)).strftime("%Y%m%d%H%M")


def rfc(days_ago):
    return (NOW - timedelta(days=days_ago)).strftime("%Y-%m-%dT%H:%M:%SZ")


def set_age(path, days=0, hours=0):
    t = (NOW - timedelta(days=days, hours=hours)).timestamp()
    os.utime(path, (t, t), follow_symlinks=False)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        base = os.path.realpath(self.tmp.name)
        self.root = os.path.join(base, "srv", "reports")
        os.makedirs(self.root)
        self.outside = os.path.join(base, "outside")
        os.makedirs(self.outside)
        self.conf = os.path.join(base, "conf")
        self.write_conf("root = %s\n" % self.root)

    def write_conf(self, text):
        with open(self.conf, "w") as f:
            f.write(text)

    def helper(self):
        return mod.Helper(self.conf, now=NOW)

    def call(self, request):
        try:
            return self.helper().handle(request)
        except mod.Refusal as r:
            return {"ok": False, "error": r.code}

    def report(self, node, stamp, mtime_days=30):
        d = os.path.join(self.root, node)
        os.makedirs(d, exist_ok=True)
        p = os.path.join(d, stamp + ".json")
        with open(p, "w") as f:
            f.write("{}")
        if mtime_days is not None:
            set_age(p, days=mtime_days)
        return p

    def delete(self, paths=(), dirs=(), days=10, dry=False):
        return self.call(
            {"command": "delete", "paths": list(paths), "dirs": list(dirs), "before": rfc(days), "dry_run": dry}
        )

    def reasons(self, answer):
        return {s["path"]: s["reason"] for s in answer["skipped"]}


class Configuration(Base):
    def test_check_reports_the_root(self):
        a = self.call({"command": "check"})
        self.assertEqual((a["ok"], a["version"], a["root"]), (True, 1, self.root))

    def test_bad_configuration_is_not_configured(self):  # (b)
        link = os.path.join(self.tmp.name, "link")
        os.symlink(self.root, link)
        wide = os.path.join(self.root, "..", "wide")
        os.makedirs(wide)
        os.chmod(wide, 0o777)
        bad = [
            "",
            "floor_days = 7\n",
            "root = /\n",
            "root = relative/dir\n",
            "root = /srv\n",
            "root = %s\n" % link,
            "root = %s\n" % os.path.realpath(wide),
            "root = %s/nope\n" % self.root,
            "root = %s\nfloor_days = 6\n" % self.root,
            "root = %s\nmin_dir_age_hours = 1\n" % self.root,
            "root = %s/\n" % self.root,
        ]
        for text in bad:
            self.write_conf(text)
            self.assertEqual(self.call({"command": "check"}), {"ok": False, "error": "not_configured"}, text)
        os.unlink(self.conf)
        self.assertEqual(self.call({"command": "check"})["error"], "not_configured")

    def test_unknown_command_and_bad_request(self):
        self.assertEqual(self.call({"command": "rm"})["error"], "invalid")
        self.assertEqual(self.call([])["error"], "invalid")

    def test_other_arguments_exit_2(self):  # (f)
        for args in ([], ["serve", "x"], ["list"], ["--help"]):
            r = subprocess.run([sys.executable, "-I", SCRIPT] + args, input=b"", capture_output=True)
            self.assertEqual(r.returncode, 2, args)

    def test_python_environment_is_ignored(self):  # (g)
        evil = os.path.join(self.tmp.name, "evil")
        os.makedirs(evil)
        with open(os.path.join(evil, "json.py"), "w") as f:
            f.write("raise SystemExit(99)\n")
        env = dict(os.environ, PYTHONPATH=evil, PYTHONSTARTUP=os.path.join(evil, "json.py"))
        r = subprocess.run(
            [sys.executable, "-I", SCRIPT, "serve"], input=b'{"command":"check"}', env=env, capture_output=True
        )
        self.assertEqual(json.loads(r.stdout.decode())["error"], "not_configured")  # the real conf is absent here
        self.assertEqual(r.returncode, 1)


class Listing(Base):
    def page(self, cursor=None, limit=1000):
        return self.call({"command": "list", "cursor": cursor, "limit": limit})

    def test_pages_are_complete_without_duplicates(self):  # (h)
        for n in ("a.example", "b.example", "c.example"):
            for d in (30, 20, 10):
                self.report(n, ts(d))
        everything, cursor = [], None
        while True:
            a = self.page(cursor, 4)
            everything += [e["path"] for e in a["entries"]]
            cursor = a["next_cursor"]
            if cursor is None:
                break
        self.assertEqual(len(everything), len(set(everything)))
        self.assertEqual(len(everything), 3 + 9)
        self.assertEqual(everything, [e["path"] for e in self.page()["entries"]])

    def test_stable_across_deletions(self):
        paths = [self.report("n%d" % i, ts(30)) for i in range(3)]
        first = self.page(None, 2)
        os.unlink(paths[0])
        rest = self.page(first["next_cursor"], 100)
        seen = [e["path"] for e in first["entries"]] + [e["path"] for e in rest["entries"]]
        self.assertEqual(len(seen), len(set(seen)))
        self.assertIn("n2/" + os.path.basename(paths[2]), seen)

    def test_symlinked_node_is_listed_and_not_followed(self):  # (i)
        with open(os.path.join(self.outside, "secret.json"), "w") as f:
            f.write("{}")
        os.symlink(self.outside, os.path.join(self.root, "evil"))
        a = self.page()
        self.assertEqual([(e["path"], e["kind"]) for e in a["entries"]], [("evil", "symlink")])

    def test_limit_is_checked(self):
        for bad in (0, 1001, None, "5", True):
            self.assertEqual(self.call({"command": "list", "cursor": None, "limit": bad})["error"], "invalid")


class Deletion(Base):
    def test_escapes_are_skipped_and_targets_untouched(self):  # (j)
        target = os.path.join(self.outside, "x.json")
        with open(target, "w") as f:
            f.write("{}")
        os.symlink("/", os.path.join(self.root, "evil"))
        real = self.report("n", ts(30))
        os.makedirs(os.path.join(self.root, "n", "sub"))
        for p in (
            os.path.join(self.root, "n", "sub", ts(30) + ".json"),
            os.path.join(self.root, ts(30) + ".json"),
            os.path.join(self.root, "n", "notes.txt"),
            os.path.join(self.root, "n", ts(30) + ".yaml"),
        ):
            with open(p, "w") as f:
                f.write("x")
        evil = [
            "../x.json",
            "/etc/passwd",
            "n/../../x.json",
            "n/sub/%s.json" % ts(30),
            "%s.json" % ts(30),
            "n/notes.txt",
            "n/%s.yaml" % ts(30),
            "n\\%s.json" % ts(30),
            "n/%s.json\0" % ts(30),
            "evil/%s.json" % ts(30),
            "",
        ]
        a = self.delete(evil + ["n/" + os.path.basename(real)])
        self.assertEqual(a["deleted"], ["n/" + os.path.basename(real)])
        r = self.reasons(a)
        for p in evil:
            self.assertIn(r[p], ("outside_root", "pattern_mismatch", "not_found"), p)
        self.assertEqual(r["evil/%s.json" % ts(30)], "outside_root")
        self.assertTrue(os.path.exists(target))
        self.assertTrue(os.path.exists(os.path.join(self.root, "n", "sub")))

    def test_symlinked_report_leaves_the_target(self):  # (k)
        target = os.path.join(self.outside, "t.json")
        with open(target, "w") as f:
            f.write("{}")
        os.makedirs(os.path.join(self.root, "n"))
        os.symlink(target, os.path.join(self.root, "n", ts(30) + ".json"))
        a = self.delete(["n/%s.json" % ts(30)])
        self.assertEqual(a["skipped"][0]["reason"], "not_regular_file")
        self.assertTrue(os.path.exists(target))

    def test_swapped_for_a_link_after_the_check(self):  # (l)
        target = os.path.join(self.outside, "t.json")
        with open(target, "w") as f:
            f.write("{}")
        p = self.report("n", ts(30))
        os.unlink(p)
        os.symlink(target, p)  # what the swap leaves: unlinkat removes the link only
        os.unlink(p, dir_fd=os.open(os.path.dirname(p), os.O_RDONLY))
        self.assertTrue(os.path.exists(target))
        self.assertFalse(os.path.lexists(p))

    def test_age_rules(self):  # (m)
        old_name_recent_mtime = self.report("n", ts(30), mtime_days=2)
        recent_name_old_mtime = self.report("n", ts(3), mtime_days=60)
        bad_date = self.report("n", "202613451200", mtime_days=40)
        bad_date_recent = self.report("m", "202613451200", mtime_days=2)
        today_mtime = self.report("m", ts(30))
        set_age(today_mtime, hours=1)
        ok = [os.path.basename(p) for p in (old_name_recent_mtime, bad_date)]
        a = self.delete(
            [
                "n/" + os.path.basename(old_name_recent_mtime),
                "n/" + os.path.basename(recent_name_old_mtime),
                "n/202613451200.json",
                "m/202613451200.json",
                "m/" + os.path.basename(today_mtime),
            ]
        )
        self.assertEqual(sorted(a["deleted"]), sorted(["n/" + ok[0], "n/" + ok[1]]))
        r = self.reasons(a)
        self.assertEqual(r["n/" + os.path.basename(recent_name_old_mtime)], "too_recent")
        self.assertEqual(r["m/202613451200.json"], "too_recent")
        self.assertEqual(r["m/" + os.path.basename(today_mtime)], "too_recent")

    def test_floors(self):  # (n)
        self.report("n", ts(30))
        for days in (6, 0, -3):
            self.assertEqual(self.delete(["n/%s.json" % ts(30)], days=days)["error"], "invalid")
        self.write_conf("root = %s\nfloor_days = 20\n" % self.root)
        self.assertEqual(self.delete(["n/%s.json" % ts(30)], days=10)["error"], "invalid")
        self.assertEqual(self.delete(["n/%s.json" % ts(30)], days=21)["ok"], True)
        bad = {"command": "delete", "paths": [], "before": "yesterday"}
        self.assertEqual(self.call(bad)["error"], "invalid")

    def test_directories(self):  # (o)
        full = os.path.join(self.root, "full")
        os.makedirs(full)
        open(os.path.join(full, "x"), "w").close()
        set_age(full, days=10)
        young = os.path.join(self.root, "young")
        os.makedirs(young)
        set_age(young, hours=3)
        os.symlink(self.outside, os.path.join(self.root, "link"))
        gone = os.path.join(self.root, "gone")
        os.makedirs(gone)
        set_age(gone, days=10)
        a = self.delete(dirs=["full", "young", "link", "gone", "missing", "../x", "a/b"])
        r = self.reasons(a)
        self.assertEqual(a["dirs_removed"], ["gone"])
        self.assertEqual(r["full"], "not_empty")
        self.assertEqual(r["young"], "too_recent")
        self.assertEqual(r["link"], "not_a_directory")
        self.assertEqual(r["missing"], "not_found")
        self.assertEqual(r["../x"], "outside_root")
        self.assertEqual(r["a/b"], "pattern_mismatch")
        self.assertFalse(os.path.exists(gone))
        self.assertTrue(os.path.exists(self.outside))

    def test_a_directory_emptied_by_the_same_call_waits(self):
        p = self.report("n", ts(30))
        set_age(os.path.dirname(p), days=10)
        for dry in (True, False):
            a = self.delete(["n/" + os.path.basename(p)], ["n"], dry=dry)
            self.assertEqual(self.reasons(a), {"n": "too_recent"})
            if dry:
                self.assertTrue(os.path.exists(p))
        self.assertFalse(os.path.exists(p))

    def test_dry_run_matches_and_changes_nothing(self):  # (p)
        files = [self.report("n", ts(30 + i)) for i in range(3)]
        paths = ["n/" + os.path.basename(f) for f in files] + ["n/%s.json" % ts(1), "../x"]
        dry = self.delete(paths, dry=True)
        self.assertTrue(all(os.path.exists(f) for f in files))
        real = self.delete(paths)
        strip = lambda a: {k: v for k, v in a.items() if k != "dry_run"}
        self.assertEqual(strip(dry), strip(real))
        self.assertTrue(dry["dry_run"] and not real["dry_run"])
        self.assertFalse(any(os.path.exists(f) for f in files))

    def test_item_limit_and_duplicates(self):  # (q)
        self.assertEqual(self.delete(["n/%s.json" % ts(30)] * 101)["error"], "invalid")
        self.assertEqual(self.delete(["n/%s.json" % ts(30)] * 50, ["a"] * 51)["error"], "invalid")
        p = self.report("n", ts(30))
        name = "n/" + os.path.basename(p)
        a = self.delete([name, name])
        self.assertEqual(a["deleted"], [name])
        self.assertEqual(a["skipped"], [{"path": name, "reason": "duplicate"}])

    def test_every_item_is_accounted_for_once(self):
        files = [self.report("n", ts(30 + i)) for i in range(3)]
        paths = ["n/" + os.path.basename(f) for f in files] + ["x/%s.json" % ts(30), "../e"]
        a = self.delete(paths, ["nothing"])
        listed = a["deleted"] + a["dirs_removed"] + [s["path"] for s in a["skipped"]]
        self.assertEqual(sorted(listed), sorted(paths + ["nothing"]))
        self.assertEqual(a["counts"], {"deleted": 3, "dirs_removed": 0, "skipped": 3})

    def test_errors_carry_no_paths(self):
        self.write_conf("root = %s/nope\n" % self.root)
        out = json.dumps(self.call({"command": "check"}))
        self.assertNotIn(self.root, out)


class Serve(Base):
    def test_serve_reads_and_answers_json(self):
        import io

        out = io.BytesIO()
        status = mod.serve(io.BytesIO(b'{"command":"check"}'), out, self.helper())
        self.assertEqual((status, json.loads(out.getvalue())["ok"]), (0, True))
        out = io.BytesIO()
        status = mod.serve(io.BytesIO(b"not json"), out, self.helper())
        self.assertEqual((status, json.loads(out.getvalue())), (1, {"ok": False, "error": "invalid"}))
        out = io.BytesIO()
        status = mod.serve(io.BytesIO(b" " * (mod.MAX_REQUEST + 1)), out, self.helper())
        self.assertEqual(status, 1)


if __name__ == "__main__":
    unittest.main()
