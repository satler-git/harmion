#!/usr/bin/env python3
"""Generate Markdown release notes for a native ``v*`` tag.

Only the Python 3 standard library is used.  The script inspects a git
repository (the current directory by default) and writes the notes to
standard output.
"""

import argparse
import os
import re
import subprocess
import sys

TAG_RE = re.compile(r"^v(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?$")
CONVENTIONAL_RE = re.compile(
    r"^(?P<type>[A-Za-z]+)"
    r"(?:\((?P<scope>[^)]*)\))?"
    r"(?P<breaking>!)?"
    r":\s*(?P<description>.+)$"
)
BREAKING_RE = re.compile(r"BREAKING[ -]CHANGE:\s*(?P<text>.*)")
RELEASE_COMMIT_RE = re.compile(r"^chore\(release\):")

SECTIONS = (
    ("Breaking Changes", "breaking"),
    ("Features", "features"),
    ("Bug Fixes", "fixes"),
    ("Refactoring & Performance", "refactor_perf"),
    ("Documentation", "docs"),
    ("Other Changes", "other"),
)


class GitError(RuntimeError):
    pass


def run_git(args, cwd, git_dir=None):
    cmd = ["git"]
    if git_dir:
        cmd.extend(["--git-dir", git_dir])
    cmd.extend(args)
    proc = subprocess.run(
        cmd,
        cwd=cwd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip()
        raise GitError(f"git {' '.join(args)} failed: {detail}")
    return proc.stdout


def parse_tag(name):
    match = TAG_RE.fullmatch(name)
    if not match:
        return None
    major, minor, patch, rc = match.groups()
    return (int(major), int(minor), int(patch), int(rc) if rc is not None else None)


def tag_sort_key(parsed):
    major, minor, patch, rc = parsed
    # Stable releases sort after prereleases of the same version.
    if rc is None:
        return (major, minor, patch, 1, 0)
    return (major, minor, patch, 0, rc)


def resolve_prev_tag(tag, tag_parsed, cwd, git_dir):
    target_key = tag_sort_key(tag_parsed)
    target_is_rc = tag_parsed[3] is not None
    merged = run_git(["tag", "--merged", tag], cwd, git_dir)
    candidates = []
    for name in (line.strip() for line in merged.splitlines()):
        if not name or name == tag:
            continue
        # Only native tags belong to this lane: node-v*, mote-v*, folio-v*,
        # sdk-v*, *-nightly.* and anything else are ignored by TAG_RE.
        parsed = parse_tag(name)
        if parsed is None:
            continue
        if not target_is_rc and parsed[3] is not None:
            continue
        key = tag_sort_key(parsed)
        if key >= target_key:
            continue
        candidates.append((key, name))
    if not candidates:
        return None
    return max(candidates, key=lambda item: (item[0], item[1]))[1]


def collect_commits(tag, prev_tag, cwd, git_dir):
    revision_range = f"{prev_tag}..{tag}" if prev_tag else tag
    out = run_git(
        [
            "log",
            "--no-merges",
            "--format=%H%x1f%s%x1f%b%x1e",
            revision_range,
            "--",
        ],
        cwd,
        git_dir,
    )
    commits = []
    for record in out.split("\x1e"):
        record = record.strip("\n")
        if not record:
            continue
        parts = record.split("\x1f", 2)
        if len(parts) != 3:
            continue
        sha, subject, body = (part.strip() for part in parts)
        if RELEASE_COMMIT_RE.match(subject):
            continue
        commits.append(parse_commit(sha, subject, body))
    return commits


def parse_commit(sha, subject, body):
    match = CONVENTIONAL_RE.match(subject)
    if match:
        commit_type = match.group("type").lower()
        scope = match.group("scope")
        bang = match.group("breaking") is not None
        description = match.group("description").strip()
    else:
        commit_type = None
        scope = None
        bang = False
        description = subject.strip()
    breaking_match = BREAKING_RE.search(body)
    return {
        "sha": sha,
        "short_sha": sha[:7],
        "type": commit_type,
        "scope": scope or None,
        "description": description,
        "breaking": bang or breaking_match is not None,
    }


def classify(commits):
    buckets = {key: [] for _, key in SECTIONS}
    for commit in commits:
        if commit["breaking"]:
            buckets["breaking"].append(commit)
        commit_type = commit["type"]
        if commit_type == "feat":
            buckets["features"].append(commit)
        elif commit_type == "fix":
            buckets["fixes"].append(commit)
        elif commit_type in ("refactor", "perf"):
            buckets["refactor_perf"].append(commit)
        elif commit_type == "docs":
            buckets["docs"].append(commit)
        else:
            buckets["other"].append(commit)
    return buckets


def format_entry(commit):
    if commit["scope"]:
        return f"- **{commit['scope']}**: {commit['description']} ({commit['short_sha']})"
    return f"- {commit['description']} ({commit['short_sha']})"


def render_notes(tag, full_sha, prev_tag, commits, repo):
    range_text = f"`{prev_tag}..{tag}`" if prev_tag else f"`{tag}` (all history)"
    lines = [
        f"# {tag}",
        "",
        f"- **Tag**: `{tag}`",
        f"- **Commit**: `{full_sha[:7]}` (`{full_sha}`)",
        f"- **Range**: {range_text}",
        "",
        "Install:",
        "",
        "```sh",
        f"harmion-update --version {tag}",
        "```",
        "",
    ]
    if not commits:
        lines.extend(["No notable changes.", ""])
    else:
        buckets = classify(commits)
        for title, key in SECTIONS:
            entries = buckets[key]
            if not entries:
                continue
            lines.append(f"## {title}")
            lines.append("")
            lines.extend(format_entry(commit) for commit in entries)
            lines.append("")
    if prev_tag:
        lines.append(
            f"**Full Changelog**: https://github.com/{repo}/compare/{prev_tag}...{tag}"
        )
    return "\n".join(lines).rstrip() + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Generate Markdown release notes for a native v* tag."
    )
    parser.add_argument("--tag", required=True, help="Target tag (e.g. v0.6.0)")
    parser.add_argument(
        "--prev-tag",
        help="Explicit previous tag; auto-resolved when omitted",
    )
    parser.add_argument(
        "--repo",
        default="satler-git/harmion",
        help="owner/repo used in the Full Changelog link",
    )
    parser.add_argument(
        "--cwd",
        default=None,
        help="Directory to run git in (defaults to the current directory)",
    )
    parser.add_argument(
        "--git-dir",
        default=None,
        help="Explicit git directory (passed to git --git-dir)",
    )
    args = parser.parse_args(argv)

    cwd = os.path.abspath(args.cwd) if args.cwd else os.getcwd()
    git_dir = args.git_dir
    if git_dir and not os.path.isabs(git_dir):
        git_dir = os.path.abspath(os.path.join(cwd, git_dir))

    tag_parsed = parse_tag(args.tag)
    if tag_parsed is None:
        print(
            f"generate-release-notes: invalid native tag: {args.tag}",
            file=sys.stderr,
        )
        return 2

    try:
        full_sha = run_git(
            ["rev-parse", "--verify", f"{args.tag}^{{commit}}"], cwd, git_dir
        ).strip()
        prev_tag = args.prev_tag
        if prev_tag is None:
            prev_tag = resolve_prev_tag(args.tag, tag_parsed, cwd, git_dir)
        commits = collect_commits(args.tag, prev_tag, cwd, git_dir)
    except GitError as exc:
        print(f"generate-release-notes: {exc}", file=sys.stderr)
        return 1

    sys.stdout.write(render_notes(args.tag, full_sha, prev_tag, commits, args.repo))
    return 0


if __name__ == "__main__":
    sys.exit(main())
