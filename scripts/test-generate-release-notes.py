#!/usr/bin/env python3
"""Regression tests for scripts/generate-release-notes.py."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().with_name("generate-release-notes.py")


def run_git(args, cwd):
    return subprocess.run(
        ["git", *args],
        cwd=cwd,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ).stdout


class ReleaseNotesTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self._tmp.name)
        run_git(["init", "-q", "-b", "main"], self.repo)
        run_git(["config", "user.name", "Test User"], self.repo)
        run_git(["config", "user.email", "test@example.com"], self.repo)
        run_git(["config", "commit.gpgsign", "false"], self.repo)
        run_git(["config", "tag.gpgSign", "false"], self.repo)

    def tearDown(self):
        self._tmp.cleanup()

    def commit(self, subject, body=None):
        args = ["commit", "-q", "--allow-empty", "-m", subject]
        if body is not None:
            args.extend(["-m", body])
        run_git(args, self.repo)
        return run_git(["rev-parse", "HEAD"], self.repo).strip()

    def tag(self, name, ref="HEAD"):
        run_git(["tag", name, ref], self.repo)

    def notes(self, *args):
        return subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--cwd",
                str(self.repo),
                *args,
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )

    def assert_ok(self, proc):
        if proc.returncode != 0:
            self.fail(
                f"script exited {proc.returncode}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
            )

    @staticmethod
    def section(output, title):
        lines = output.splitlines()
        header = f"## {title}"
        if header not in lines:
            return None
        start = lines.index(header) + 1
        end = len(lines)
        for index in range(start, len(lines)):
            if lines[index].startswith("## "):
                end = index
                break
        return "\n".join(lines[start:end])

    def test_skips_other_lane_and_nightly_tags(self):
        self.commit("feat: baseline")
        self.tag("v0.5.0")
        for name in (
            "node-v0.5.0",
            "mote-v0.5.0",
            "folio-v0.1.0",
            "folio-v0.1.0-nightly.627",
        ):
            self.tag(name)
        self.commit("feat(core): lane feature")
        self.tag("v0.6.0")

        proc = self.notes("--tag", "v0.6.0")
        self.assert_ok(proc)
        output = proc.stdout

        self.assertIn("- **Range**: `v0.5.0..v0.6.0`", output)
        self.assertIn("## Features", output)
        self.assertIn("- **core**: lane feature", output)
        self.assertNotIn("baseline", output)
        self.assertIn(
            "**Full Changelog**: https://github.com/satler-git/harmion/compare/v0.5.0...v0.6.0",
            output,
        )
        self.assertIn("harmion-update --version v0.6.0", output)

    def test_rc_comparison_resolution(self):
        self.commit("feat: baseline")
        self.tag("v0.5.0")
        rc1 = self.commit("feat: rc1 feature")
        self.tag("v0.6.0-rc.1")
        rc2 = self.commit("fix: rc2 fix")
        self.tag("v0.6.0-rc.2")
        self.commit("docs: final docs")
        self.tag("v0.6.0")

        rc2_proc = self.notes("--tag", "v0.6.0-rc.2")
        self.assert_ok(rc2_proc)
        self.assertIn("- **Range**: `v0.6.0-rc.1..v0.6.0-rc.2`", rc2_proc.stdout)
        self.assertIn("- rc2 fix", rc2_proc.stdout)
        self.assertNotIn("rc1 feature", rc2_proc.stdout)

        rc1_proc = self.notes("--tag", "v0.6.0-rc.1")
        self.assert_ok(rc1_proc)
        self.assertIn("- **Range**: `v0.5.0..v0.6.0-rc.1`", rc1_proc.stdout)
        self.assertIn("- rc1 feature", rc1_proc.stdout)

        stable_proc = self.notes("--tag", "v0.6.0")
        self.assert_ok(stable_proc)
        self.assertIn("- **Range**: `v0.5.0..v0.6.0`", stable_proc.stdout)
        self.assertIn("- rc1 feature", stable_proc.stdout)
        self.assertIn("- rc2 fix", stable_proc.stdout)
        self.assertIn("- final docs", stable_proc.stdout)
        self.assertEqual(stable_proc.stdout.count(rc1[:7]), 1)
        self.assertEqual(stable_proc.stdout.count(rc2[:7]), 1)

    def test_merge_and_release_commits_are_excluded(self):
        self.commit("feat: baseline")
        self.tag("v0.5.0")
        run_git(["checkout", "-q", "-b", "feature"], self.repo)
        self.commit("feat: branch change")
        run_git(["checkout", "-q", "main"], self.repo)
        self.commit("chore(release): bump version to 0.6.0")
        run_git(["merge", "-q", "--no-ff", "feature", "-m", "Merge branch 'feature'"], self.repo)
        self.tag("v0.6.0")

        proc = self.notes("--tag", "v0.6.0")
        self.assert_ok(proc)
        output = proc.stdout
        self.assertIn("- branch change", output)
        self.assertNotIn("Merge branch", output)
        self.assertNotIn("chore(release)", output)
        self.assertNotIn("bump version", output)

    def test_conventional_commit_classification(self):
        self.commit("feat: baseline")
        self.tag("v0.5.0")

        hashes = {}
        entries = [
            ("feat(api): add endpoint", None),
            ("fix: correct bug", None),
            ("refactor(core): simplify code", None),
            ("perf: faster path", None),
            ("docs: update guide", None),
            ("chore: cleanup", None),
            ("random change without conventional prefix", None),
            ("feat(cli)!: remove flag", None),
            ("fix(db): handle edge", "BREAKING CHANGE: schema changed"),
            ("refactor(store): split module", "BREAKING-CHANGE: storage format changed"),
            ("unknown(kind): mystery change", None),
        ]
        for subject, body in entries:
            sha = self.commit(subject, body)
            hashes[subject] = sha
        self.tag("v0.6.0")

        proc = self.notes("--tag", "v0.6.0")
        self.assert_ok(proc)
        output = proc.stdout

        titles = [
            "Breaking Changes",
            "Features",
            "Bug Fixes",
            "Refactoring & Performance",
            "Documentation",
            "Other Changes",
        ]
        positions = [output.index(f"## {title}") for title in titles]
        self.assertEqual(positions, sorted(positions))

        breaking = self.section(output, "Breaking Changes")
        features = self.section(output, "Features")
        fixes = self.section(output, "Bug Fixes")
        refactor_perf = self.section(output, "Refactoring & Performance")
        docs = self.section(output, "Documentation")
        other = self.section(output, "Other Changes")

        self.assertIn(f"- **cli**: remove flag ({hashes['feat(cli)!: remove flag'][:7]})", breaking)
        self.assertIn(
            f"- **db**: handle edge ({hashes['fix(db): handle edge'][:7]})", breaking
        )
        self.assertIn(
            f"- **store**: split module ({hashes['refactor(store): split module'][:7]})",
            breaking,
        )

        self.assertIn(f"- **api**: add endpoint ({hashes['feat(api): add endpoint'][:7]})", features)
        self.assertIn(
            f"- **cli**: remove flag ({hashes['feat(cli)!: remove flag'][:7]})", features
        )

        self.assertIn(
            f"- correct bug ({hashes['fix: correct bug'][:7]})", fixes
        )
        self.assertIn(
            f"- **db**: handle edge ({hashes['fix(db): handle edge'][:7]})", fixes
        )

        self.assertIn(
            f"- **core**: simplify code ({hashes['refactor(core): simplify code'][:7]})",
            refactor_perf,
        )
        self.assertIn(
            f"- faster path ({hashes['perf: faster path'][:7]})", refactor_perf
        )
        self.assertIn(
            f"- **store**: split module ({hashes['refactor(store): split module'][:7]})",
            refactor_perf,
        )

        self.assertIn(
            f"- update guide ({hashes['docs: update guide'][:7]})", docs
        )

        self.assertIn(f"- cleanup ({hashes['chore: cleanup'][:7]})", other)
        self.assertIn(
            f"- random change without conventional prefix "
            f"({hashes['random change without conventional prefix'][:7]})",
            other,
        )
        self.assertIn(
            f"- **kind**: mystery change ({hashes['unknown(kind): mystery change'][:7]})",
            other,
        )

    def test_initial_tag_without_previous_native_tag(self):
        self.commit("chore: initial setup")
        self.tag("node-v0.5.0")
        self.commit("feat: first native feature")
        self.tag("v0.1.0")

        proc = self.notes("--tag", "v0.1.0")
        self.assert_ok(proc)
        output = proc.stdout
        self.assertIn("- **Range**: `v0.1.0` (all history)", output)
        self.assertIn("## Features", output)
        self.assertIn("- first native feature", output)
        self.assertIn("## Other Changes", output)
        self.assertIn("- initial setup", output)
        self.assertNotIn("Full Changelog", output)

    def test_no_notable_changes(self):
        self.commit("chore(release): prepare v0.2.0")
        self.tag("v0.2.0")

        proc = self.notes("--tag", "v0.2.0")
        self.assert_ok(proc)
        self.assertIn("No notable changes.", proc.stdout)
        self.assertNotIn("## ", proc.stdout)
        self.assertNotIn("Full Changelog", proc.stdout)

    def test_multiple_tags_on_same_commit(self):
        self.commit("feat: shared commit")
        self.tag("v0.5.0")
        self.tag("v0.6.0")

        proc = self.notes("--tag", "v0.6.0")
        self.assert_ok(proc)
        output = proc.stdout
        self.assertIn("- **Range**: `v0.5.0..v0.6.0`", output)
        self.assertIn("No notable changes.", output)
        self.assertIn(
            "**Full Changelog**: https://github.com/satler-git/harmion/compare/v0.5.0...v0.6.0",
            output,
        )

    def test_explicit_prev_tag_and_repo(self):
        self.commit("feat: first change")
        self.tag("v0.5.0")
        self.commit("feat: second change")
        self.tag("v0.6.0")
        self.commit("feat: third change")
        self.tag("v0.7.0")

        proc = self.notes(
            "--tag", "v0.7.0", "--prev-tag", "v0.5.0", "--repo", "example/harmion"
        )
        self.assert_ok(proc)
        output = proc.stdout
        self.assertIn("- **Range**: `v0.5.0..v0.7.0`", output)
        self.assertIn("- second change", output)
        self.assertIn("- third change", output)
        self.assertIn(
            "**Full Changelog**: https://github.com/example/harmion/compare/v0.5.0...v0.7.0",
            output,
        )

    def test_invalid_tag_is_rejected(self):
        self.commit("feat: baseline")
        proc = self.notes("--tag", "0.6.0")
        self.assertEqual(proc.returncode, 2)
        self.assertIn("invalid native tag", proc.stderr)


if __name__ == "__main__":
    unittest.main()
