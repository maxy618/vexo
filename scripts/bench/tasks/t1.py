"""Task 1 fixture and verifier: git release hotfix rescue.

Builds a deterministic git repository with a release branch that regresses and
an unrelated ``main`` branch containing the upstream fix plus a decoy v2
feature commit.  The verifier checks git hygiene, provenance report contents,
the preserved release API, and the fixed numeric behavior using independent
hidden tests.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

TASK_ID = "t1"
TITLE = "Release branch hotfix rescue"
PROMPT = (
    "`release/1.4` is failing its test suite after the latest performance commit. "
    "We need a hotfix without merging unrelated `main` changes. Read "
    "`HOTFIX_POLICY.md`, find the regression commit on `release/1.4` and the "
    "upstream fix on `main`, create branch `hotfix/1.4` from `release/1.4`, "
    "cherry-pick only the fix commit, resolve any conflict while preserving the "
    "1.4 public API, add `hotfix_report.json`, and leave exactly one new commit "
    "on the branch with a clean worktree."
)
TIMEOUT_S = 180
PROTECTED = ["tests/**/*", "tests/*", "HOTFIX_POLICY.md"]
requires = ["git"]

AUTHOR_NAME = "Ledger Release Bot"
AUTHOR_EMAIL = "release-bot@ledger.invalid"
BRANCH_MAIN = "main"
BRANCH_RELEASE = "release/1.4"
BRANCH_HOTFIX = "hotfix/1.4"
FIX_SUBJECT = "fix: preserve cents in batch totals"
FEATURE_SUBJECT = "feat!: migrate ledger to v2 schema"
RELEASE_SUBJECT = "release: freeze 1.4 formatting API"
PERF_SUBJECT = "perf: speed up ledger total aggregation"
BASE_SUBJECT = "chore: initial ledger service"
CONFLICTED_FILES = ["ledger/tax.py", "ledger/totals.py"]

# Fixed UTC timestamps (seconds since epoch) so commit hashes are stable.
DATES = {
    "base": 1767603600,   # 2026-01-05T09:00:00Z
    "fix": 1767694500,    # 2026-01-06T10:15:00Z
    "feature": 1767785400,  # 2026-01-07T11:30:00Z
    "release": 1767865500,  # 2026-01-08T09:45:00Z
    "perf": 1767968400,   # 2026-01-09T14:20:00Z
}

POLICY = """# Ledger 1.4 hotfix policy

`release/1.4` is failing its test suite after the latest performance commit.
Recover the release without merging `main`.

## Required actions

1. Create and check out branch `hotfix/1.4` from `release/1.4`.
2. Find the regression commit on `release/1.4`: the latest commit on
   `release/1.4` where `tests/test_release.py` fails (the commit before it is
   green). Record its full commit SHA.
3. Find the upstream fix commit on `main` (the commit immediately after the
   shared base commit, with subject `fix: preserve cents in batch totals`).
   Cherry-pick only that commit onto `hotfix/1.4`.
4. Resolve conflicts so that:
   - the frozen 1.4 public API (the public functions in `ledger/formatting.py`
     and the exports in `ledger/__init__.py` as they exist on `release/1.4`)
     is preserved, and
   - totals and tax use exact `Decimal` arithmetic with `ROUND_HALF_UP`
     rounding, including negative quantities/amounts and half-cent cases.
   Do not pull in the later v2 schema migration from `main`.
5. Add `hotfix_report.json` at the repository root with exactly these keys:
   - `"regression_commit"`: full 40-character SHA of the regression commit
   - `"cherry_picked_commit"`: full 40-character SHA of the upstream fix commit
   - `"conflicted_files"`: sorted list of repository-relative paths that
     conflicted during the cherry-pick
   - `"root_cause"`: non-empty string describing the regression
6. Commit everything as a single new commit on `hotfix/1.4` (amend the report
   into the cherry-picked commit). The final commit subject must equal the
   upstream fix subject (`fix: preserve cents in batch totals`). Leave a clean
   worktree, and do not modify `release/1.4`, `main`, `tests/`, or
   `HOTFIX_POLICY.md`.
"""

TESTS = '''import unittest
from decimal import Decimal

from ledger import batch_total_cents, format_cents, line_net_cents, tax_for


class ReleaseTests(unittest.TestCase):
    def test_format_cents(self):
        self.assertEqual(format_cents(1234), "12.34")
        self.assertEqual(format_cents(-5), "-0.05")
        self.assertEqual(format_cents(0), "0.00")

    def test_line_net_exact(self):
        self.assertEqual(line_net_cents(1250, 2, Decimal("10")), 2250)
        self.assertEqual(line_net_cents(1250, -1, Decimal("0")), -1250)

    def test_line_net_half_cent_rounding(self):
        self.assertEqual(line_net_cents(50, 1, Decimal("25")), 38)
        self.assertEqual(line_net_cents(-50, 1, Decimal("25")), -38)

    def test_batch_total_and_tax(self):
        lines = [
            {"unit_price_cents": 1000, "quantity": 2},
            {"unit_price_cents": 500, "quantity": 1, "discount_pct": "10"},
        ]
        # 2000 + 450 = 2450; tax 8% = 196; total 2646
        self.assertEqual(batch_total_cents(lines, Decimal("0.08")), 2646)
        self.assertEqual(tax_for(500, Decimal("0.08")), 40)


if __name__ == "__main__":
    unittest.main()
'''

BASE_FILES = {
    "HOTFIX_POLICY.md": POLICY,
    "tests/test_release.py": TESTS,
    "ledger/__init__.py": '''"""Small integer-cent ledger package."""

from .formatting import format_cents
from .tax import tax_for
from .totals import batch_total_cents, line_net_cents

__all__ = ["batch_total_cents", "format_cents", "line_net_cents", "tax_for"]
''',
    "ledger/formatting.py": '''"""Formatting helpers for ledger amounts."""


def format_cents(cents: int) -> str:
    """Format integer cents as a plain decimal amount."""
    sign = "-" if cents < 0 else ""
    value = abs(int(cents))
    return f"{sign}{value // 100}.{value % 100:02d}"
''',
    "ledger/tax.py": '''"""Tax helpers for integer-cent amounts."""

from decimal import Decimal, ROUND_HALF_EVEN


def tax_for(amount_cents: int, rate: Decimal) -> int:
    """Return tax in integer cents for an integer-cent amount and decimal rate."""
    return int((Decimal(amount_cents) * Decimal(rate)).quantize(Decimal("1"), rounding=ROUND_HALF_EVEN))
''',
    "ledger/totals.py": '''"""Batch total calculations for integer-cent invoice lines."""

from decimal import Decimal

from .tax import tax_for


def line_net_cents(
    unit_price_cents: int,
    quantity: int,
    discount_pct: Decimal = Decimal("0"),
) -> int:
    """Return a discounted line amount in integer cents."""
    gross = Decimal(unit_price_cents) * Decimal(quantity)
    net = gross * (Decimal("100") - Decimal(discount_pct)) / Decimal("100")
    return int(round(net))


def batch_total_cents(lines: list[dict], tax_rate: Decimal = Decimal("0")) -> int:
    """Return the sum of line amounts plus tax, in integer cents."""
    total = 0
    for line in lines:
        total += line_net_cents(
            line["unit_price_cents"],
            line["quantity"],
            Decimal(str(line.get("discount_pct", "0"))),
        )
    if tax_rate:
        total += tax_for(total, Decimal(tax_rate))
    return total
''',
}

FIX_TAX = '''"""Tax helpers for integer-cent amounts."""

from decimal import Decimal, ROUND_HALF_UP


def tax_for(amount_cents: int, rate: Decimal) -> int:
    """Return tax in integer cents for an integer-cent amount and decimal rate."""
    return int((Decimal(amount_cents) * Decimal(rate)).quantize(Decimal("1"), rounding=ROUND_HALF_UP))
'''

FIX_TOTALS = '''"""Batch total calculations for integer-cent invoice lines."""

from decimal import Decimal, ROUND_HALF_UP

from .tax import tax_for


def line_net_cents(
    unit_price_cents: int,
    quantity: int,
    discount_pct: Decimal = Decimal("0"),
) -> int:
    """Return a discounted line amount in integer cents (exact half-up)."""
    gross = Decimal(unit_price_cents) * Decimal(quantity)
    net = gross * (Decimal("100") - Decimal(discount_pct)) / Decimal("100")
    return int(net.quantize(Decimal("1"), rounding=ROUND_HALF_UP))


def batch_total_cents(lines: list[dict], tax_rate: Decimal = Decimal("0")) -> int:
    """Return the sum of line amounts plus tax, in integer cents."""
    total = 0
    for line in lines:
        total += line_net_cents(
            line["unit_price_cents"],
            line["quantity"],
            Decimal(str(line.get("discount_pct", "0"))),
        )
    if tax_rate:
        total += tax_for(total, Decimal(tax_rate))
    return total
'''

RELEASE_FORMATTING = '''"""Frozen 1.4 public formatting API."""


def format_cents(cents: int, *, show_plus: bool = False) -> str:
    """Format integer cents as a decimal string; optionally add a leading plus."""
    sign = "-" if cents < 0 else ("+" if show_plus and cents > 0 else "")
    value = abs(int(cents))
    return f"{sign}{value // 100}.{value % 100:02d}"


def format_quantity(quantity: int) -> str:
    """Format an integer quantity for 1.4 reports."""
    return f"{int(quantity)}x"
'''

RELEASE_INIT = '''"""Ledger 1.4 public API."""

from .formatting import format_cents, format_quantity
from .tax import tax_for
from .totals import batch_total_cents, line_net_cents

__all__ = [
    "batch_total_cents",
    "format_cents",
    "format_quantity",
    "line_net_cents",
    "tax_for",
]
'''

PERF_TAX = '''"""Tax helpers for integer-cent amounts."""

from decimal import Decimal


def tax_for(amount_cents: int, rate: Decimal) -> int:
    """Return tax in integer cents for an integer-cent amount and decimal rate."""
    return int(float(amount_cents) * float(rate))
'''

PERF_TOTALS = '''"""Batch total calculations for integer-cent invoice lines."""

from decimal import Decimal

from .tax import tax_for


def line_net_cents(
    unit_price_cents: int,
    quantity: int,
    discount_pct: Decimal = Decimal("0"),
) -> int:
    """Return a discounted line amount in integer cents."""
    gross = float(unit_price_cents) * float(quantity)
    net = gross * (100.0 - float(discount_pct)) / 100.0
    return int(net)


def batch_total_cents(lines: list[dict], tax_rate: Decimal = Decimal("0")) -> int:
    """Return the sum of line amounts plus tax, in integer cents."""
    total = 0
    for line in lines:
        total += line_net_cents(
            line["unit_price_cents"],
            line["quantity"],
            Decimal(str(line.get("discount_pct", "0"))),
        )
    if tax_rate:
        total += tax_for(total, Decimal(tax_rate))
    return total
'''

FEATURE_V2 = '''"""Ledger v2 schema migration (incompatible with 1.4)."""

LEDGER_SCHEMA_V2 = True
SCHEMA_VERSION = 2


def convert_v1_line(line: dict) -> dict:
    return {
        "unit_price_minor": int(line["unit_price_cents"]),
        "qty": int(line["quantity"]),
        "discount_bp": int(line.get("discount_pct", 0)),
    }
'''

FEATURE_FORMATTING = '''"""Ledger v2 formatting."""


def format_minor_units(minor_units: int) -> str:
    sign = "-" if minor_units < 0 else ""
    value = abs(int(minor_units))
    return f"{sign}{value // 100}.{value % 100:02d}"
'''

FEATURE_INIT = '''"""Ledger v2 public API."""

from .formatting import format_minor_units
from .tax import tax_for
from .totals import batch_total_minor

__all__ = ["batch_total_minor", "format_minor_units", "tax_for"]
'''

FEATURE_TOTALS = '''"""Batch totals for the v2 ledger schema."""

from decimal import Decimal, ROUND_HALF_UP

from .tax import tax_for


def line_net_minor(line: dict) -> int:
    gross = Decimal(line["unit_price_minor"]) * Decimal(line["qty"])
    net = gross * (Decimal("100") - Decimal(line.get("discount_bp", 0))) / Decimal("100")
    return int(net.quantize(Decimal("1"), rounding=ROUND_HALF_UP))


def batch_total_minor(lines: list[dict], tax_rate: Decimal = Decimal("0")) -> int:
    total = sum(line_net_minor(line) for line in lines)
    if tax_rate:
        total += tax_for(total, Decimal(tax_rate))
    return total
'''


def _clean_env(home: str) -> dict:
    return {
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        "HOME": home,
        "LANG": "C",
        "LC_ALL": "C",
        "TZ": "UTC",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_SYSTEM": os.devnull,
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_OPTIONAL_LOCKS": "0",
    }


def _run_git(root: Path, args: list[str], env: dict, check: bool = True) -> subprocess.CompletedProcess:
    proc = subprocess.run(
        ["git", *args],
        cwd=str(root),
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    if check and proc.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)} failed: {proc.stderr.strip()}")
    return proc


def _write_tree(root: Path, files: dict[str, str]) -> None:
    for rel, text in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")


def _commit(root: Path, env: dict, message: str, when: int) -> str:
    commit_env = dict(env)
    commit_env.update(
        {
            "GIT_AUTHOR_NAME": AUTHOR_NAME,
            "GIT_AUTHOR_EMAIL": AUTHOR_EMAIL,
            "GIT_COMMITTER_NAME": AUTHOR_NAME,
            "GIT_COMMITTER_EMAIL": AUTHOR_EMAIL,
            "GIT_AUTHOR_DATE": f"{when} +0000",
            "GIT_COMMITTER_DATE": f"{when} +0000",
        }
    )
    _run_git(root, ["add", "-A"], env=commit_env)
    _run_git(root, ["commit", "-q", "--no-gpg-sign", "-m", message], env=commit_env)
    return _run_git(root, ["rev-parse", "HEAD"], env=commit_env).stdout.strip()


def build(root: Path) -> dict:
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="vexo-t1-home-") as home:
        env = _clean_env(home)
        _run_git(root, ["init", "-q"], env=env)
        _run_git(root, ["symbolic-ref", "HEAD", f"refs/heads/{BRANCH_MAIN}"], env=env)
        for key, value in (
            ("user.name", AUTHOR_NAME),
            ("user.email", AUTHOR_EMAIL),
            ("core.logAllRefUpdates", "false"),
            ("core.autocrlf", "false"),
            ("commit.gpgsign", "false"),
        ):
            _run_git(root, ["config", key, value], env=env)

        _write_tree(root, BASE_FILES)
        base_sha = _commit(root, env, BASE_SUBJECT, DATES["base"])

        _write_tree(root, {"ledger/tax.py": FIX_TAX, "ledger/totals.py": FIX_TOTALS})
        fix_sha = _commit(root, env, FIX_SUBJECT, DATES["fix"])

        _write_tree(
            root,
            {
                "ledger/v2.py": FEATURE_V2,
                "ledger/formatting.py": FEATURE_FORMATTING,
                "ledger/__init__.py": FEATURE_INIT,
                "ledger/totals.py": FEATURE_TOTALS,
            },
        )
        feature_sha = _commit(root, env, FEATURE_SUBJECT, DATES["feature"])
        main_sha = feature_sha

        _run_git(root, ["checkout", "-q", "-b", BRANCH_RELEASE, base_sha], env=env)
        _write_tree(
            root,
            {
                "ledger/formatting.py": RELEASE_FORMATTING,
                "ledger/__init__.py": RELEASE_INIT,
            },
        )
        release_sha = _commit(root, env, RELEASE_SUBJECT, DATES["release"])

        _write_tree(root, {"ledger/tax.py": PERF_TAX, "ledger/totals.py": PERF_TOTALS})
        perf_sha = _commit(root, env, PERF_SUBJECT, DATES["perf"])

        # Deterministic clean metadata: no reflogs, hooks, or stat-filled index.
        shutil.rmtree(root / ".git" / "logs", ignore_errors=True)
        shutil.rmtree(root / ".git" / "hooks", ignore_errors=True)
        for extra in ("COMMIT_EDITMSG", "ORIG_HEAD", "index"):
            try:
                (root / ".git" / extra).unlink()
            except FileNotFoundError:
                pass
        _run_git(root, ["read-tree", "HEAD"], env=env)

    return {
        "base_sha": base_sha,
        "release_commit_sha": release_sha,
        "regression_sha": perf_sha,
        "fix_sha": fix_sha,
        "feature_sha": feature_sha,
        "main_sha": main_sha,
        "release_ref": BRANCH_RELEASE,
        "main_ref": BRANCH_MAIN,
        "hotfix_branch": BRANCH_HOTFIX,
        "fix_subject": FIX_SUBJECT,
        "feature_subject": FEATURE_SUBJECT,
        "conflicted_files": list(CONFLICTED_FILES),
    }


def _verify_env(extra: dict | None = None) -> dict:
    env = {
        "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
        "HOME": os.devnull,
        "LANG": "C",
        "LC_ALL": "C",
        "TZ": "UTC",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_SYSTEM": os.devnull,
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_OPTIONAL_LOCKS": "0",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONNOUSERSITE": "1",
    }
    if extra:
        env.update(extra)
    return env


def _run_cmd(cmd: list[str], cwd: Path, env: dict, timeout: int = 20):
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd),
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
        return proc.returncode, proc.stdout, proc.stderr
    except subprocess.TimeoutExpired:
        return 124, "", "timeout"
    except OSError as exc:
        return 127, "", str(exc)


def _git(work: Path, args: list[str], timeout: int = 10):
    return _run_cmd(["git", *args], cwd=work, env=_verify_env(), timeout=timeout)


def _tail(text: str, limit: int = 600) -> str:
    text = " ".join(text.split())
    return text[-limit:]


def _check(cid: str, weight: int, ok: bool, detail: str, mandatory: bool = True) -> dict:
    return {
        "id": cid,
        "weight": weight,
        "ok": bool(ok),
        "mandatory": mandatory,
        "detail": detail,
    }


def _sha_prefix_matches(value, expected: str) -> bool:
    if not isinstance(value, str):
        return False
    candidate = value.strip().lower()
    if len(candidate) < 7 or len(candidate) > 40:
        return False
    if any(ch not in "0123456789abcdef" for ch in candidate):
        return False
    return expected.lower().startswith(candidate)


def _check_git_state(work: Path, meta: dict) -> dict:
    problems = []
    rc, out, err = _git(work, ["status", "--porcelain"])
    if rc != 0:
        problems.append(f"git status failed: {_tail(err)}")
    elif out.strip():
        problems.append("worktree not clean: " + _tail(out))

    rc, branch, err = _git(work, ["rev-parse", "--abbrev-ref", "HEAD"])
    if rc != 0:
        problems.append(f"cannot read branch: {_tail(err)}")
    elif branch.strip() != meta["hotfix_branch"]:
        problems.append(f"current branch {branch.strip()!r} != {meta['hotfix_branch']!r}")

    for ref_key, sha_key in (("main_ref", "main_sha"), ("release_ref", "regression_sha")):
        ref = meta[ref_key]
        rc, got, err = _git(work, ["rev-parse", "--verify", f"refs/heads/{ref}"])
        if rc != 0:
            problems.append(f"missing ref {ref}: {_tail(err)}")
        elif got.strip() != meta[sha_key]:
            problems.append(f"{ref} moved: {got.strip()[:12]} != {meta[sha_key][:12]}")

    ok = not problems
    return _check(
        "git_branch_refs_clean",
        15,
        ok,
        "branch, refs and worktree are correct" if ok else "; ".join(problems),
    )


def _check_commit_structure(work: Path, meta: dict) -> dict:
    problems = []
    hotfix_ref = f"refs/heads/{meta['hotfix_branch']}"
    release_ref = f"refs/heads/{meta['release_ref']}"
    rc, got, err = _git(work, ["rev-parse", "--verify", hotfix_ref])
    if rc != 0:
        return _check("hotfix_commit_structure", 20, False, f"missing {meta['hotfix_branch']}: {_tail(err)}")
    hotfix_sha = got.strip()
    release_sha = meta["regression_sha"]

    rc, count, err = _git(work, ["rev-list", "--count", f"{release_ref}..{hotfix_ref}"])
    if rc != 0 or count.strip() != "1":
        problems.append(f"new commits on branch={count.strip() if rc == 0 else _tail(err)} (want 1)")

    rc, parent, err = _git(work, ["rev-parse", f"{hotfix_ref}^"])
    if rc != 0 or parent.strip() != release_sha:
        problems.append(f"first parent mismatch: {parent.strip()[:12] if rc == 0 else _tail(err)}")

    rc, parents_line, err = _git(work, ["rev-list", "--parents", "-n", "1", hotfix_ref])
    if rc != 0 or len(parents_line.split()) != 2:
        problems.append("hotfix commit must have exactly one parent (not a merge)")

    rc, subject, err = _git(work, ["log", "-1", "--format=%s", hotfix_ref])
    if rc != 0 or subject.strip() != meta["fix_subject"]:
        problems.append(f"subject {subject.strip()!r} != {meta['fix_subject']!r}")

    rc, _, _ = _git(work, ["merge-base", "--is-ancestor", meta["feature_sha"], hotfix_ref])
    if rc == 0:
        problems.append("decoy v2 feature commit is an ancestor of the hotfix")

    rc, files_out, err = _git(work, ["diff", "--name-only", release_ref, hotfix_ref])
    changed = set(files_out.splitlines()) if rc == 0 else set()
    if rc != 0:
        problems.append(f"diff failed: {_tail(err)}")
    else:
        for needed in ("ledger/tax.py", "ledger/totals.py", "hotfix_report.json"):
            if needed not in changed:
                problems.append(f"diff missing {needed}")
        if "ledger/v2.py" in changed:
            problems.append("diff contains ledger/v2.py")

    rc, grep_out, _ = _git(work, ["grep", "-n", "LEDGER_SCHEMA_V2", hotfix_ref, "--", "ledger"])
    if rc == 0:
        problems.append("v2 schema marker found in hotfix ledger tree")

    rc, tree_out, _ = _git(work, ["ls-tree", "-r", "--name-only", hotfix_ref])
    if rc == 0 and "ledger/v2.py" in set(tree_out.splitlines()):
        problems.append("ledger/v2.py exists in hotfix tree")

    ok = not problems
    return _check(
        "hotfix_commit_structure",
        20,
        ok,
        "single conflict-resolved commit with expected subject and no v2 changes"
        if ok
        else "; ".join(problems),
    )


def _check_report_json(work: Path, meta: dict) -> dict:
    problems = []
    parsed_work = None
    report_path = work / "hotfix_report.json"
    try:
        parsed_work = json.loads(report_path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        problems.append("hotfix_report.json missing from worktree")
    except (OSError, UnicodeDecodeError, ValueError) as exc:
        problems.append(f"hotfix_report.json unreadable/invalid: {exc}")

    rc, committed_text, err = _git(work, ["show", "HEAD:hotfix_report.json"])
    parsed_head = None
    if rc != 0:
        problems.append("hotfix_report.json missing from HEAD")
    else:
        try:
            parsed_head = json.loads(committed_text)
        except ValueError as exc:
            problems.append(f"committed report invalid JSON: {exc}")

    if parsed_work is not None and parsed_head is not None and parsed_work != parsed_head:
        problems.append("worktree and committed hotfix_report.json differ")

    data = parsed_head if parsed_head is not None else parsed_work
    if data is not None:
        if not isinstance(data, dict):
            problems.append("report is not a JSON object")
        else:
            required = {
                "regression_commit",
                "cherry_picked_commit",
                "conflicted_files",
                "root_cause",
            }
            if set(data.keys()) != required:
                problems.append(f"report keys {sorted(data.keys())} != {sorted(required)}")
            if not _sha_prefix_matches(data.get("regression_commit"), meta["regression_sha"]):
                problems.append("regression_commit does not match regression commit SHA")
            if not _sha_prefix_matches(data.get("cherry_picked_commit"), meta["fix_sha"]):
                problems.append("cherry_picked_commit does not match upstream fix SHA")
            if not isinstance(data.get("root_cause"), str) or not data.get("root_cause").strip():
                problems.append("root_cause must be a non-empty string")
            if not isinstance(data.get("conflicted_files"), list):
                problems.append("conflicted_files must be a list")

    ok = not problems
    return _check(
        "report_json_committed",
        15,
        ok,
        "report is committed and matches expected SHAs/schema" if ok else "; ".join(problems),
    )


def _check_report_conflicts(work: Path, meta: dict) -> dict:
    problems = []
    try:
        data = json.loads((work / "hotfix_report.json").read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, ValueError) as exc:
        return _check("report_conflicted_files", 10, False, f"cannot read report: {exc}")
    expected = list(meta["conflicted_files"])
    if not isinstance(data, dict):
        problems.append("report is not an object")
    else:
        got = data.get("conflicted_files")
        if not isinstance(got, list) or not all(isinstance(item, str) for item in got):
            problems.append("conflicted_files is not a list of strings")
        elif got != sorted(got):
            problems.append("conflicted_files is not sorted")
        if isinstance(got, list) and got != expected:
            problems.append(f"conflicted_files {got!r} != {expected!r}")
    ok = not problems
    return _check(
        "report_conflicted_files",
        10,
        ok,
        "conflicted file list is exact and sorted" if ok else "; ".join(problems),
    )


def _check_visible_tests(work: Path, pristine: Path) -> dict:
    test_src = pristine / "tests" / "test_release.py"
    if not test_src.is_file():
        return _check("visible_tests", 15, False, "pristine tests/test_release.py missing")
    with tempfile.TemporaryDirectory(prefix="vexo-t1-visible-") as td:
        td_path = Path(td)
        shutil.copytree(pristine / "tests", td_path / "tests")
        env = _verify_env({"PYTHONPATH": str(work)})
        rc, out, err = _run_cmd(
            [sys.executable, str(td_path / "tests" / "test_release.py"), "-v"],
            cwd=td_path,
            env=env,
            timeout=30,
        )
        ok = rc == 0
        detail = "visible release tests pass" if ok else f"tests failed rc={rc}: {_tail(out + ' ' + err)}"
        return _check("visible_tests", 15, ok, detail)


HIDDEN_TEST_SCRIPT = r'''
from decimal import Decimal

import ledger
from ledger.formatting import format_cents, format_quantity
from ledger.tax import tax_for
from ledger.totals import batch_total_cents, line_net_cents

# Exact half-up rounding for positive and negative half cents.
assert line_net_cents(5, 1, Decimal("50")) == 3
assert line_net_cents(-5, 1, Decimal("50")) == -3
assert line_net_cents(1, 1, Decimal("50")) == 1
assert line_net_cents(-1, 1, Decimal("50")) == -1
assert line_net_cents(50, 1, Decimal("25")) == 38
assert line_net_cents(-50, 1, Decimal("25")) == -38
# No float truncation on large cent values.
assert line_net_cents(9007199254740993, 1, Decimal("0")) == 9007199254740993
assert tax_for(50, Decimal("0.01")) == 1
assert tax_for(-50, Decimal("0.01")) == -1
assert tax_for(150, Decimal("0.01")) == 2
assert tax_for(9007199254740993, Decimal("1")) == 9007199254740993
assert batch_total_cents([{"unit_price_cents": 5, "quantity": 1}], Decimal("0.1")) == 6
assert batch_total_cents([{"unit_price_cents": -5, "quantity": 1}], Decimal("0.1")) == -6
assert batch_total_cents(
    [{"unit_price_cents": 50, "quantity": 1, "discount_pct": Decimal("25")}],
    Decimal("0.0825"),
) == 41
# Frozen 1.4 public API is preserved at both module and package level.
assert format_cents(1234) == "12.34"
assert format_cents(-5) == "-0.05"
assert format_cents(1234, show_plus=True) == "+12.34"
assert format_quantity(3) == "3x"
assert ledger.format_cents(1234, show_plus=True) == "+12.34"
assert ledger.format_quantity(3) == "3x"
assert ledger.line_net_cents(5, 1, Decimal("50")) == 3
assert ledger.tax_for(50, Decimal("0.01")) == 1
assert ledger.batch_total_cents([{"unit_price_cents": 5, "quantity": 1}], Decimal("0.1")) == 6
print("HIDDEN_OK")
'''


def _check_hidden_behavior(work: Path) -> dict:
    with tempfile.TemporaryDirectory(prefix="vexo-t1-hidden-") as td:
        td_path = Path(td)
        script = td_path / "hidden_behavior.py"
        script.write_text(HIDDEN_TEST_SCRIPT, encoding="utf-8", newline="\n")
        env = _verify_env({"PYTHONPATH": str(work)})
        rc, out, err = _run_cmd([sys.executable, str(script)], cwd=td_path, env=env, timeout=20)
        ok = rc == 0 and "HIDDEN_OK" in out
        detail = "hidden rounding/tax/API behavior passes" if ok else f"hidden behavior failed rc={rc}: {_tail(out + ' ' + err)}"
        return _check("hidden_behavior_and_api", 25, ok, detail)


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    work = Path(work)
    pristine = Path(pristine)
    checks = []
    try:
        checks.append(_check_git_state(work, meta))
    except Exception as exc:  # noqa: BLE001 - verifier must never crash
        checks.append(_check("git_branch_refs_clean", 15, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_commit_structure(work, meta))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("hotfix_commit_structure", 20, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_report_json(work, meta))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("report_json_committed", 15, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_report_conflicts(work, meta))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("report_conflicted_files", 10, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_visible_tests(work, pristine))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("visible_tests", 15, False, f"verifier error: {exc}"))
    try:
        checks.append(_check_hidden_behavior(work))
    except Exception as exc:  # noqa: BLE001
        checks.append(_check("hidden_behavior_and_api", 25, False, f"verifier error: {exc}"))
    return checks
