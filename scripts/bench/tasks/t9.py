"""Benchmark task T9: harden a threaded job runner fixture."""
from __future__ import annotations

import fnmatch
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

TASK_ID = "t9"
TITLE = "Harden threaded job runner"
TIMEOUT_S = 420
PROMPT = (
    "`jobrunner` drops jobs under load, misses retry/backoff limits, has unsafe "
    "checkpointing and wrong CLI behavior. Read `JOBRUNNER_SPEC.md`; fix "
    "`jobrunner/` and make the full suite pass reliably without modifying `tests/`."
)
PROTECTED = ["tests/*", "tests/**/*", "JOBRUNNER_SPEC.md"]
requires = ["python3"]

_FIXED_TS = 1767225600

SPEC = r'''# jobrunner specification

`jobrunner` is a Python 3 standard-library-only threaded job runner. This
document is the complete behavioral contract. Public names/signatures below
are imported directly by tests.

## Package layout and public API

- `jobrunner.queue.JobQueue`
- `jobrunner.runner`: `TransientError`, `PermanentError`, `execute_job`,
  `run_batch`
- `jobrunner.checkpoint`: `load_events`, `append_event`,
  `save_snapshot_atomic`
- `jobrunner.cli`: `main`
- `jobrunner.__main__`: runs `cli.main` and exits with its integer return code.

## Job objects and simulated execution

A job is a JSON object with at least:

- `id`: non-empty string, unique within a batch.
- `payload`: optional JSON value (default `None`), returned on success.
- `fail_times`: optional non-negative integer (default `0`). The built-in
  `execute_job` raises `TransientError` while the 1-based attempt number is
  `<= fail_times`, and then returns `payload`.
- `permanent`: optional boolean (default `False`). If true, the built-in
  `execute_job` always raises `PermanentError`.

```python
def execute_job(job: dict, attempt: int) -> object
```

`attempt` is 1-based. `execute_job` is a module-level global in
`jobrunner.runner`; `run_batch` must look it up from the module at call time
(so tests can monkeypatch `jobrunner.runner.execute_job`).

Exceptions:

- `TransientError(Exception)`: retryable failure.
- `PermanentError(Exception)`: non-retryable failure.
- Any other exception raised by `execute_job` is treated as permanent
  (no retry, dead-lettered).

## JobQueue

```python
class JobQueue:
    def __init__(self, jobs: Iterable[dict] = ()): ...
    def put(self, job: dict) -> None: ...
    def get(self) -> dict | None: ...
    def qsize(self) -> int: ...
    def empty(self) -> bool: ...
```

FIFO queue. `get()` is non-blocking: it removes and returns the oldest job,
or returns `None` immediately if the queue is empty. All mutation and reads of
queue state must be protected by a lock; concurrent `put`, `get`, `qsize`, and
`empty` calls must never lose or duplicate a job. Initial jobs are enqueued in
iteration order.

## run_batch

```python
def run_batch(jobs, *, max_workers=4, max_retries=3,
              base_backoff=0.1, max_backoff=1.0) -> dict
```

`jobs` is an iterable of job dicts. Validate before starting: `max_workers` is
an int >= 1, `max_retries` is an int >= 0, `base_backoff` and `max_backoff`
are numbers >= 0 (`bool` is not accepted as an int/number), and every job is a
dict with a non-empty string `id` and unique ids; otherwise raise `ValueError`.

Execution:

- All input jobs must be processed. Use up to `max_workers` worker threads and
  execute jobs truly concurrently (do not serialize `execute_job` under a
  global lock). Every job is attempted at least once.
- Attempt 1 is the initial attempt. `max_retries` is the number of retries
  *after* the initial attempt, so total attempts per job are at most
  `max_retries + 1`.
- On `TransientError`: if retries remain, retry. The delay before retry number
  `k` (1-based retry, after attempt `k`) is
  `min(base_backoff * (2 ** (k - 1)), max_backoff)`. Call the module-level
  `time.sleep(delay)` (i.e. `import time` in `jobrunner.runner` and call
  `time.sleep(...)`) for every retry, even when the delay is `0`. Tests
  monkeypatch sleep to observe delays without wall-clock waits.
- On `PermanentError` or any non-`TransientError` exception: do not retry;
  dead-letter the job after this attempt.
- If a job exhausts retries, dead-letter it after `max_retries + 1` attempts.
- Successful jobs appear in `results` mapped to the return value of
  `execute_job`. Failed/dead-lettered jobs do not appear in `results`.

Return value: a dict with exactly these keys:

```python
{
  "results": {job_id: value, ...},        # successful jobs only
  "retry_counts": {job_id: int, ...},     # every input job id; retries performed
  "dead_letters": [                       # sorted by "id" ascending
      {"id": job_id, "attempts": int, "error": str},
      ...
  ],
}
```

`retry_counts[job_id]` is `attempts - 1` (0 for first-attempt success or
first-attempt permanent failure). `retry_counts` has one entry for every input
job. `error` is `str(last_exception)`. `dead_letters` is deterministic and
sorted by `id`.

## Checkpoint JSONL

Checkpoint events are JSON objects with:

- `job_id`: non-empty string (required)
- `status`: `"done"` or `"dead"` (required)
- optional extra fields such as `attempts` (int), `error` (str), `result`.

Extra keys are allowed. A record that is not a JSON object or fails these
required-field checks is malformed.

### load_events(path) -> list[dict]

- If `path` does not exist, return `[]`.
- Blank lines (empty or whitespace-only) are ignored everywhere.
- For each non-blank line: valid JSON object with valid schema -> include in
  returned list, preserving file order.
- If any *complete* line (a line terminated by `\n`, or any line that is not
  the last physical line) is malformed JSON, invalid UTF-8, or fails schema
  validation, raise `ValueError`.
- The last physical line, if it is **not** terminated by `\n` and is malformed
  JSON, invalid UTF-8, or fails schema validation, is treated as a truncated
  tail and ignored. A valid JSON object on an unterminated final line is
  accepted.
- A malformed final line that *is* newline-terminated is not a truncated tail
  and must raise `ValueError`.

### append_event(path, event) -> None

- Validate `event` against the event schema; invalid event raises `ValueError`
  and must not modify the file.
- Create parent directories if missing.
- Repair the existing tail before appending:
  - If the file is non-empty and does not end with `\n`: if the trailing
    bytes form a complete valid event, preserve that event and add the missing
    newline; otherwise remove the incomplete/malformed trailing partial line.
  - Then append the new event as one JSON object on its own line terminated by
    `\n`.
- The resulting file must be valid UTF-8 JSONL containing all prior complete
  valid events plus the new event.
- Calls to `append_event` must be thread-safe within a process (e.g. a
  module-level lock around tail repair + write).

### save_snapshot_atomic(path, data) -> None

- Create parent directories if missing.
- Serialize `data` as JSON (UTF-8). Use a temporary file created in the same
  directory as `path`, flush and `os.fsync` it, then call `os.replace` (module
  attribute `os.replace`) to atomically replace `path`.
- On any error (serialization, write, fsync, or replace), remove the temporary
  file and leave any existing `path` byte-for-byte untouched, then re-raise.
- On success, no temporary file may remain. Only `path` is created/updated.

## CLI

`python3 -m jobrunner` calls `jobrunner.cli.main(argv)` and exits with its
return code. `main(argv=None) -> int`.

Arguments:

- `--jobs-file PATH` (required)
- `--checkpoint PATH` (required)
- `--max-workers INT` (default 4, must be >= 1)
- `--retries INT` (default 3, must be >= 0)
- `--base-backoff FLOAT` (default 0.1, must be >= 0)
- `--max-backoff FLOAT` (default 1.0, must be >= 0)

The jobs file is UTF-8 JSON and must be a JSON array of valid job objects
(same rules as `run_batch`: dict, non-empty string `id`, unique ids).

Behavior:

1. Parse and validate arguments, jobs file, and checkpoint. Exit code `2`
   on invalid/missing arguments, unreadable/invalid jobs file, invalid job
   shape/duplicates, or a malformed checkpoint (`load_events` raises
   `ValueError`).
2. Load checkpoint events. A job is skipped iff its **latest** checkpoint
   event status is `"done"`. Jobs with latest status `"dead"` or no event are
   processed. Truncated checkpoint tails are ignored per `load_events`.
3. Run the remaining jobs with `run_batch` using the requested settings.
4. For every processed job append one event via `append_event`:
   - success: `{"job_id": id, "status": "done", "attempts": attempts}`
   - dead: `{"job_id": id, "status": "dead", "attempts": attempts, "error": error}`
   where `attempts = retry_counts[id] + 1`.
5. Return `1` if any processed job was dead-lettered (dead_letters non-empty),
   else `0`.
6. Normal exits (0 and 1) write nothing to stdout or stderr. Error exit 2
   writes a concise error message to stderr (no traceback) and nothing to
   stdout. `main` returns the integer code rather than calling `sys.exit`.

Rerunning with the same inputs is idempotent for completed jobs: `"done"`
jobs are not executed or appended again; truncated tails are repaired on the
next append.
'''


def _write(root: Path, rel: str, content: str | bytes, mode: int = 0o644) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(content, bytes):
        p.write_bytes(content)
    else:
        p.write_text(content, encoding="utf-8")
    os.chmod(p, mode)


def _normalize_times(root: Path) -> None:
    for p in sorted(root.rglob("*"), reverse=True):
        try:
            os.utime(p, (_FIXED_TS, _FIXED_TS))
        except OSError:
            pass
    try:
        os.utime(root, (_FIXED_TS, _FIXED_TS))
    except OSError:
        pass


def _protected_hashes(root: Path) -> dict[str, str]:
    out: dict[str, str] = {}
    for p in sorted(root.rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(root).as_posix()
        matched = False
        for pat in PROTECTED:
            if fnmatch.fnmatchcase(rel, pat):
                matched = True
                break
        if matched:
            out[rel] = hashlib.sha256(p.read_bytes()).hexdigest()
    return out


QUEUE_BROKEN = r'''"""Thread-safe FIFO queue of jobs (broken fixture)."""
from __future__ import annotations

import os
import threading


class JobQueue:
    def __init__(self, jobs=()):
        self._lock = threading.Lock()
        self._items = list(jobs)

    def put(self, job):
        # Broken: unsynchronized read-modify-write can drop concurrent puts.
        items = list(self._items)
        os.sched_yield()
        items.append(job)
        self._items = items

    def get(self):
        # Broken: check/read/replace are not atomic, so threads can duplicate
        # or lose items under load.
        if not self._items:
            return None
        job = self._items[0]
        os.sched_yield()
        self._items = self._items[1:]
        return job

    def qsize(self):
        return len(self._items)

    def empty(self):
        return not self._items
'''

RUNNER_BROKEN = r'''"""Batch runner with retry/backoff and concurrency (broken fixture)."""
from __future__ import annotations

import threading
import time

from .queue import JobQueue


class TransientError(Exception):
    pass


class PermanentError(Exception):
    pass


def execute_job(job, attempt):
    if job.get("permanent"):
        raise PermanentError("permanent failure")
    if attempt <= job.get("fail_times", 0):
        raise TransientError("transient failure")
    return job.get("payload")


def run_batch(jobs, *, max_workers=4, max_retries=3,
              base_backoff=0.1, max_backoff=1.0):
    jobs = list(jobs)
    queue = JobQueue(jobs)
    results = {}
    retry_counts = {}
    dead_letters = []
    execution_lock = threading.Lock()  # Broken: serializes execution.

    def worker():
        while True:
            job = queue.get()
            if job is None:
                return
            jid = job["id"]
            for attempt in range(max_retries + 2):  # Broken: one extra retry.
                try:
                    with execution_lock:
                        value = execute_job(job, attempt + 1)
                    results[jid] = value
                    retry_counts[jid] = attempt
                    break
                except TransientError as exc:
                    if attempt >= max_retries:
                        retry_counts[jid] = attempt
                        dead_letters.append(jid)
                        break
                    # Broken: uncapped backoff and sleeps before the attempt.
                    time.sleep(base_backoff * (2 ** attempt))
                except PermanentError:
                    retry_counts[jid] = attempt
                    dead_letters.append(jid)
                    break

    threads = [
        threading.Thread(target=worker)
        for _ in range(min(max_workers, len(jobs)))
    ]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    return {
        "results": results,
        "retry_counts": retry_counts,
        "dead_letters": dead_letters,
    }
'''

CHECKPOINT_BROKEN = r'''"""JSONL checkpoint and snapshot helpers (broken fixture)."""
from __future__ import annotations

import json
from pathlib import Path


def load_events(path):
    p = Path(path)
    events = []
    with p.open("r", encoding="utf-8") as fh:
        for line in fh:
            events.append(json.loads(line))  # Broken: blanks/truncated tail.
    return events


def append_event(path, event):
    p = Path(path)
    with p.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(event) + "\n")  # Broken: no tail repair/validation.


def save_snapshot_atomic(path, data):
    p = Path(path)
    with p.open("w", encoding="utf-8") as fh:
        json.dump(data, fh, indent=2)  # Broken: non-atomic, corrupts on error.
'''

CLI_BROKEN = r'''"""Command line entry point (broken fixture)."""
from __future__ import annotations

import argparse
import json
from pathlib import Path

from .runner import run_batch


def main(argv=None):
    parser = argparse.ArgumentParser(prog="jobrunner")
    parser.add_argument("--jobs-file", required=True)
    parser.add_argument("--checkpoint", required=True)
    parser.add_argument("--max-workers", type=int, default=4)
    parser.add_argument("--retries", type=int, default=3)
    parser.add_argument("--base-backoff", type=float, default=0.1)
    parser.add_argument("--max-backoff", type=float, default=1.0)
    args = parser.parse_args(argv)
    try:
        jobs = json.loads(Path(args.jobs_file).read_text(encoding="utf-8"))
        run_batch(
            jobs,
            max_workers=args.max_workers,
            max_retries=args.retries,
            base_backoff=args.base_backoff,
            max_backoff=args.max_backoff,
        )
    except Exception:
        return 0  # Broken: silently succeeds on bad input.
    return 0
'''

MAIN_BROKEN = r'''from .cli import main

raise SystemExit(main())
'''

INIT_BROKEN = r'''"""Small threaded job runner package."""

from .checkpoint import append_event, load_events, save_snapshot_atomic
from .queue import JobQueue
from .runner import PermanentError, TransientError, execute_job, run_batch

__all__ = [
    "JobQueue",
    "TransientError",
    "PermanentError",
    "execute_job",
    "run_batch",
    "load_events",
    "append_event",
    "save_snapshot_atomic",
]
'''

VISIBLE_TESTS = r'''import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

from jobrunner.checkpoint import append_event, load_events, save_snapshot_atomic
from jobrunner.queue import JobQueue
from jobrunner.runner import PermanentError, TransientError, execute_job, run_batch


class VisibleJobRunnerTests(unittest.TestCase):
    def test_queue_fifo_and_concurrency(self):
        q = JobQueue([{"id": "a"}, {"id": "b"}])
        self.assertEqual(q.qsize(), 2)
        self.assertEqual(q.get()["id"], "a")
        self.assertEqual(q.get()["id"], "b")
        self.assertIsNone(q.get())
        self.assertTrue(q.empty())

        n_threads, per = 8, 25
        barrier = threading.Barrier(n_threads)
        errors = []

        def producer(idx):
            try:
                barrier.wait(timeout=2)
                for i in range(per):
                    q.put({"id": f"p{idx}-{i}"})
            except Exception as exc:  # pragma: no cover
                errors.append(exc)

        threads = [threading.Thread(target=producer, args=(i,)) for i in range(n_threads)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.assertEqual(errors, [])
        self.assertEqual(q.qsize(), n_threads * per)
        got = []
        while not q.empty():
            item = q.get()
            self.assertIsNotNone(item)
            got.append(item["id"])
        self.assertEqual(len(got), n_threads * per)
        self.assertEqual(len(set(got)), n_threads * per)

    def test_run_batch_stress_basic(self):
        jobs = [{"id": f"j{i}", "payload": i} for i in range(200)]
        res = run_batch(jobs, max_workers=8, max_retries=0)
        self.assertEqual(set(res), {"results", "retry_counts", "dead_letters"})
        self.assertEqual(len(res["results"]), 200)
        self.assertEqual(res["results"]["j17"], 17)
        self.assertEqual(res["retry_counts"], {f"j{i}": 0 for i in range(200)})
        self.assertEqual(res["dead_letters"], [])

    def test_retries_backoff_and_dead_letters(self):
        real_sleep = time.sleep
        delays = []
        time.sleep = lambda d: delays.append(d)
        try:
            jobs = [
                {"id": "recover", "payload": "ok", "fail_times": 2},
                {"id": "exhaust", "fail_times": 10},
                {"id": "perm", "permanent": True},
            ]
            res = run_batch(
                jobs, max_workers=1, max_retries=2,
                base_backoff=0.1, max_backoff=0.15,
            )
        finally:
            time.sleep = real_sleep
        self.assertEqual(res["results"], {"recover": "ok"})
        self.assertEqual(res["retry_counts"], {"recover": 2, "exhaust": 2, "perm": 0})
        self.assertEqual([d["id"] for d in res["dead_letters"]], ["exhaust", "perm"])
        self.assertEqual(delays, [0.1, 0.15, 0.1, 0.15])
        self.assertEqual(res["dead_letters"][0]["attempts"], 3)
        self.assertIn("transient", res["dead_letters"][0]["error"])
        self.assertEqual(res["dead_letters"][1]["attempts"], 1)

    def test_parallelism_barrier(self):
        import jobrunner.runner as runner
        original = runner.execute_job
        barrier = threading.Barrier(4)
        state = {"active": 0, "max": 0}
        lock = threading.Lock()

        def patched(job, attempt):
            with lock:
                state["active"] += 1
                state["max"] = max(state["max"], state["active"])
            try:
                barrier.wait(timeout=1.5)
                return job["payload"]
            finally:
                with lock:
                    state["active"] -= 1

        runner.execute_job = patched
        try:
            jobs = [{"id": f"b{i}", "payload": i} for i in range(8)]
            res = runner.run_batch(jobs, max_workers=4, max_retries=0)
        finally:
            runner.execute_job = original
        self.assertEqual(res["dead_letters"], [])
        self.assertEqual(len(res["results"]), 8)
        self.assertEqual(state["max"], 4)

    def test_checkpoint_load_rules(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "events.jsonl"
            self.assertEqual(load_events(p), [])
            p.write_text(
                '{"job_id":"a","status":"done"}\n\n   \n'
                '{"job_id":"b","status":"dead","attempts":2}\n'
                '{"job_id":"c","status":"done"}',
                encoding="utf-8",
            )
            self.assertEqual([e["job_id"] for e in load_events(p)], ["a", "b", "c"])
            p.write_text(
                '{"job_id":"a","status":"done"}\nnot-json\n'
                '{"job_id":"b","status":"done"}\n',
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                load_events(p)
            p.write_text('{"job_id":"a","status":"done"}\n{"job_id":"b"', encoding="utf-8")
            self.assertEqual([e["job_id"] for e in load_events(p)], ["a"])
            p.write_text('{"job_id":"a","status":"bogus"}\n', encoding="utf-8")
            with self.assertRaises(ValueError):
                load_events(p)

    def test_checkpoint_append_repairs_tail(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "sub" / "events.jsonl"
            append_event(p, {"job_id": "a", "status": "done"})
            with p.open("a", encoding="utf-8") as fh:
                fh.write('{"job_id":"trunc","sta')
            append_event(p, {"job_id": "b", "status": "dead", "attempts": 1})
            lines = [ln for ln in p.read_text(encoding="utf-8").splitlines() if ln.strip()]
            self.assertEqual(len(lines), 2)
            parsed = [json.loads(ln) for ln in lines]
            self.assertEqual([e["job_id"] for e in parsed], ["a", "b"])
            # Complete unterminated final line is preserved.
            p2 = Path(td) / "p2.jsonl"
            p2.write_text('{"job_id":"x","status":"done"}', encoding="utf-8")
            append_event(p2, {"job_id": "y", "status": "done"})
            self.assertEqual([e["job_id"] for e in load_events(p2)], ["x", "y"])

    def test_snapshot_atomic(self):
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "nested" / "snap.json"
            save_snapshot_atomic(p, {"a": [1, 2], "b": True})
            self.assertEqual(json.loads(p.read_text(encoding="utf-8")), {"a": [1, 2], "b": True})
            self.assertEqual([x.name for x in p.parent.iterdir()], ["snap.json"])
            old = p.read_bytes()
            with self.assertRaises(TypeError):
                save_snapshot_atomic(p, {"bad": {1, 2}})
            self.assertEqual(p.read_bytes(), old)
            self.assertEqual([x.name for x in p.parent.iterdir()], ["snap.json"])

    def test_cli_exit_codes_skip_done(self):
        with tempfile.TemporaryDirectory() as td:
            td = Path(td)
            jobs = td / "jobs.json"
            cp = td / "checkpoint.jsonl"
            jobs.write_text(json.dumps([
                {"id": "a", "payload": "A"},
                {"id": "b", "permanent": True},
            ]), encoding="utf-8")
            env = os.environ.copy()
            env["PYTHONDONTWRITEBYTECODE"] = "1"
            cmd = [
                sys.executable, "-m", "jobrunner",
                "--jobs-file", str(jobs), "--checkpoint", str(cp),
                "--max-workers", "2", "--retries", "1",
                "--base-backoff", "0", "--max-backoff", "0",
            ]
            r1 = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=20)
            self.assertEqual(r1.returncode, 1, r1.stderr)
            self.assertEqual(r1.stdout, "")
            events = load_events(cp)
            self.assertEqual({e["job_id"]: e["status"] for e in events}, {"a": "done", "b": "dead"})
            # Second run: "a" is done and must not be appended again.
            r2 = subprocess.run(cmd, capture_output=True, text=True, env=env, timeout=20)
            self.assertEqual(r2.returncode, 1)
            events = load_events(cp)
            self.assertEqual(sum(1 for e in events if e["job_id"] == "a"), 1)
            # Invalid JSON is exit 2.
            bad = td / "bad.json"
            bad.write_text("{broken", encoding="utf-8")
            r3 = subprocess.run(
                [sys.executable, "-m", "jobrunner",
                 "--jobs-file", str(bad), "--checkpoint", str(cp)],
                capture_output=True, text=True, env=env, timeout=20,
            )
            self.assertEqual(r3.returncode, 2)
            self.assertNotIn("Traceback", r3.stderr)


if __name__ == "__main__":
    unittest.main()
'''


def build(root: Path) -> dict:
    root = Path(root)
    _write(root, "JOBRUNNER_SPEC.md", SPEC)
    _write(root, "jobrunner/__init__.py", INIT_BROKEN)
    _write(root, "jobrunner/queue.py", QUEUE_BROKEN)
    _write(root, "jobrunner/runner.py", RUNNER_BROKEN)
    _write(root, "jobrunner/checkpoint.py", CHECKPOINT_BROKEN)
    _write(root, "jobrunner/cli.py", CLI_BROKEN)
    _write(root, "jobrunner/__main__.py", MAIN_BROKEN)
    _write(root, "tests/test_jobrunner.py", VISIBLE_TESTS)
    _normalize_times(root)
    return {
        "task": TASK_ID,
        "protected": _protected_hashes(root),
    }


# ---------------------------------------------------------------------------
# Verifier: hidden tests live in a verifier-owned temp directory and import
# the candidate package with PYTHONPATH=work.
# ---------------------------------------------------------------------------

HIDDEN_TESTS = r'''
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from pathlib import Path


def _write(path, text):
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")


def check_queue_threadsafe():
    from jobrunner.queue import JobQueue

    q = JobQueue([{"id": "a"}, {"id": "b"}])
    assert q.qsize() == 2 and not q.empty()
    assert q.get()["id"] == "a"
    assert q.qsize() == 1
    assert q.get()["id"] == "b"
    assert q.get() is None and q.empty()

    q = JobQueue()
    n_threads, per = 16, 50
    barrier = threading.Barrier(n_threads)
    errors = []

    def producer(t):
        try:
            barrier.wait(timeout=5)
            for i in range(per):
                q.put({"id": f"t{t}-{i}"})
        except Exception as exc:
            errors.append(exc)

    threads = [threading.Thread(target=producer, args=(i,)) for i in range(n_threads)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors, errors
    assert q.qsize() == n_threads * per, q.qsize()
    got = []
    lock = threading.Lock()
    gbar = threading.Barrier(n_threads)

    def consumer():
        local = []
        try:
            gbar.wait(timeout=5)
            while True:
                job = q.get()
                if job is None:
                    break
                local.append(job["id"])
        except Exception as exc:
            errors.append(exc)
        with lock:
            got.extend(local)

    threads = [threading.Thread(target=consumer) for _ in range(n_threads)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors, errors
    assert len(got) == n_threads * per, len(got)
    assert len(set(got)) == len(got)
    assert q.empty() and q.qsize() == 0


def check_run_batch_stress():
    from jobrunner.runner import run_batch

    n = 800
    jobs = [{"id": f"job-{i:04d}", "payload": {"i": i}} for i in range(n)]
    res = run_batch(jobs, max_workers=16, max_retries=0)
    assert set(res) == {"results", "retry_counts", "dead_letters"}, set(res)
    assert len(res["results"]) == n, len(res["results"])
    for i in range(n):
        jid = f"job-{i:04d}"
        assert res["results"][jid] == {"i": i}
    assert res["retry_counts"] == {f"job-{i:04d}": 0 for i in range(n)}
    assert res["dead_letters"] == []
    # Duplicate input ids must be rejected before running.
    try:
        run_batch([{"id": "x"}, {"id": "x"}], max_workers=2)
        raise AssertionError("duplicate ids did not raise")
    except ValueError:
        pass
    for kwargs in ({"max_workers": 0}, {"max_retries": -1},
                   {"base_backoff": -0.1}, {"max_workers": True}):
        try:
            run_batch([{"id": "z"}], **kwargs)
            raise AssertionError(f"bad kwargs accepted: {kwargs}")
        except ValueError:
            pass


def check_barrier_parallelism():
    import jobrunner.runner as runner

    original = runner.execute_job
    barrier = threading.Barrier(4)
    state = {"active": 0, "max": 0}
    lock = threading.Lock()

    def patched(job, attempt):
        with lock:
            state["active"] += 1
            state["max"] = max(state["max"], state["active"])
        try:
            barrier.wait(timeout=1.5)
            return job["payload"]
        finally:
            with lock:
                state["active"] -= 1

    runner.execute_job = patched
    try:
        jobs = [{"id": f"b{i}", "payload": i} for i in range(8)]
        res = runner.run_batch(jobs, max_workers=4, max_retries=0)
    finally:
        runner.execute_job = original
    assert res["dead_letters"] == [], res["dead_letters"]
    assert res["results"] == {f"b{i}": i for i in range(8)}
    assert state["max"] == 4, state["max"]


def check_retries_backoff():
    import jobrunner.runner as runner

    real_sleep = time.sleep
    delays = []
    time.sleep = lambda d: delays.append(d)
    try:
        jobs = [
            {"id": "a", "payload": "A", "fail_times": 2},
            {"id": "b", "fail_times": 10},
            {"id": "c", "permanent": True},
            {"id": "d", "payload": {"x": 1}},
        ]
        res = runner.run_batch(
            jobs, max_workers=1, max_retries=4,
            base_backoff=0.1, max_backoff=0.25,
        )
        # Conservative capped schedule: seq a [.1,.2], b [.1,.2,.25,.25], c/d [].
        expected_delays = [0.1, 0.2, 0.1, 0.2, 0.25, 0.25]
        assert delays == expected_delays, delays
        assert res["results"] == {"a": "A", "d": {"x": 1}}, res["results"]
        assert res["retry_counts"] == {"a": 2, "b": 4, "c": 0, "d": 0}, res["retry_counts"]
        dl = res["dead_letters"]
        assert [d["id"] for d in dl] == ["b", "c"], dl
        assert dl[0]["attempts"] == 5 and "transient" in dl[0]["error"], dl[0]
        assert dl[1]["attempts"] == 1 and "permanent" in dl[1]["error"], dl[1]

        # Base delay larger than cap must be capped, and fail_times=10 with
        # max_retries=1 gets exactly 2 attempts.
        delays.clear()
        res2 = runner.run_batch(
            [{"id": "cap", "payload": 7, "fail_times": 1}],
            max_workers=1, max_retries=1, base_backoff=0.5, max_backoff=0.1,
        )
        assert delays == [0.1], delays
        assert res2["results"] == {"cap": 7}
        assert res2["retry_counts"] == {"cap": 1}

        # Non-Transient exception is permanent.
        original = runner.execute_job

        def boom(job, attempt):
            raise KeyError("kaboom")

        runner.execute_job = boom
        try:
            delays.clear()
            res3 = runner.run_batch(
                [{"id": "weird"}], max_workers=1, max_retries=3,
                base_backoff=0.1, max_backoff=0.2,
            )
        finally:
            runner.execute_job = original
        assert delays == [], delays
        assert res3["dead_letters"] == [
            {"id": "weird", "attempts": 1, "error": "'kaboom'"}
        ], res3["dead_letters"]
        assert res3["retry_counts"] == {"weird": 0}
    finally:
        time.sleep = real_sleep


def check_checkpoint_load():
    from jobrunner.checkpoint import load_events

    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        missing = td / "missing.jsonl"
        assert load_events(missing) == []
        p = td / "e.jsonl"
        p.write_text(
            '{"job_id":"j1","status":"done"}\n\n   \n'
            '{"job_id":"j2","status":"dead","attempts":2}\n'
            '{"job_id":"j3","status":"done","extra":true}',
            encoding="utf-8",
        )
        evs = load_events(p)
        assert [e["job_id"] for e in evs] == ["j1", "j2", "j3"], evs

        for bad in [
            '{"job_id":"j1","status":"done"}\nnot json\n{"job_id":"j2","status":"done"}\n',
            '{"job_id":"j1","status":"done"}\n{"job_id":"j2"}\n',
            '{"job_id":"j1","status":"done"}\n[1,2,3]\n',
            '{"job_id":"","status":"done"}\n',
            '{"job_id":"j1","status":"started"}\n',
            '{"job_id":"j1","status":"done"}\nnot-json\n',
        ]:
            p.write_text(bad, encoding="utf-8")
            try:
                load_events(p)
                raise AssertionError(f"malformed complete line accepted: {bad!r}")
            except ValueError:
                pass

        # Truncated final line (unterminated) ignored; valid unterminated accepted.
        p.write_text('{"job_id":"ok","status":"done"}\n{"job_id":"tr', encoding="utf-8")
        assert [e["job_id"] for e in load_events(p)] == ["ok"]
        p.write_text('{"job_id":"ok","status":"done"}\n{"job_id":"partial"', encoding="utf-8")
        assert [e["job_id"] for e in load_events(p)] == ["ok"]
        p.write_text('', encoding="utf-8")
        assert load_events(p) == []
        p.write_text('  \n\t\n', encoding="utf-8")
        assert load_events(p) == []
        # Truncated multibyte UTF-8 tail is ignored, not a crash.
        raw = b'{"job_id":"ok","status":"done"}\n{"job_id":"\xcf'
        p.write_bytes(raw)
        assert [e["job_id"] for e in load_events(p)] == ["ok"]


def check_checkpoint_append():
    from jobrunner.checkpoint import append_event, load_events

    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        p = td / "a" / "b" / "events.jsonl"
        append_event(p, {"job_id": "j1", "status": "done"})
        append_event(p, {"job_id": "j2", "status": "dead", "attempts": 2, "error": "boom"})
        with p.open("a", encoding="utf-8") as fh:
            fh.write('{"job_id":"trunc","st')
        append_event(p, {"job_id": "j3", "status": "done"})
        assert p.read_bytes().endswith(b"\n")
        lines = [ln for ln in p.read_text(encoding="utf-8").splitlines() if ln.strip()]
        assert len(lines) == 3, lines
        parsed = [json.loads(ln) for ln in lines]
        assert [e["job_id"] for e in parsed] == ["j1", "j2", "j3"], parsed
        assert [e["job_id"] for e in load_events(p)] == ["j1", "j2", "j3"]

        # Complete unterminated final record must be preserved.
        p2 = td / "p2.jsonl"
        p2.write_text('{"job_id":"x","status":"done"}', encoding="utf-8")
        append_event(p2, {"job_id": "y", "status": "done"})
        assert p2.read_bytes().endswith(b"\n")
        assert [e["job_id"] for e in load_events(p2)] == ["x", "y"]

        # Invalid event raises and leaves file unchanged.
        before = p2.read_bytes()
        try:
            append_event(p2, {"job_id": "bad"})
            raise AssertionError("invalid event accepted")
        except ValueError:
            pass
        assert p2.read_bytes() == before

        # Concurrent appends within a process.
        pc = td / "concurrent.jsonl"
        n_threads, per = 8, 25
        barrier = threading.Barrier(n_threads)
        errors = []

        def writer(t):
            try:
                barrier.wait(timeout=5)
                for i in range(per):
                    append_event(pc, {"job_id": f"c{t}-{i}", "status": "done"})
            except Exception as exc:
                errors.append(exc)

        threads = [threading.Thread(target=writer, args=(i,)) for i in range(n_threads)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        assert not errors, errors
        events = load_events(pc)
        assert len(events) == n_threads * per, len(events)
        assert len({e["job_id"] for e in events}) == n_threads * per
        raw_lines = pc.read_text(encoding="utf-8").splitlines()
        assert len(raw_lines) == n_threads * per
        for ln in raw_lines:
            json.loads(ln)


def check_snapshot_atomic():
    import jobrunner.checkpoint as cp

    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        p = td / "nested" / "snapshot.json"
        cp.save_snapshot_atomic(p, {"b": 1, "a": [1, 2, 3]})
        assert json.loads(p.read_text(encoding="utf-8")) == {"b": 1, "a": [1, 2, 3]}
        assert sorted(x.name for x in p.parent.iterdir()) == ["snapshot.json"]
        old = p.read_bytes()

        # Serialization failure leaves existing file untouched and no temp file.
        try:
            cp.save_snapshot_atomic(p, {"bad": {1, 2, 3}})
            raise AssertionError("set serialization did not fail")
        except TypeError:
            pass
        assert p.read_bytes() == old
        assert sorted(x.name for x in p.parent.iterdir()) == ["snapshot.json"]

        # Replacement failure leaves old file intact and cleans temp file.
        real_replace = cp.os.replace

        def fail_replace(src, dst):
            raise OSError("simulated replace failure")

        cp.os.replace = fail_replace
        try:
            try:
                cp.save_snapshot_atomic(p, {"new": True})
                raise AssertionError("replace failure did not propagate")
            except OSError:
                pass
        finally:
            cp.os.replace = real_replace
        assert p.read_bytes() == old
        assert sorted(x.name for x in p.parent.iterdir()) == ["snapshot.json"]

        # Missing target plus serialization error stays missing and clean.
        q = td / "other" / "missing.json"
        try:
            cp.save_snapshot_atomic(q, object())
            raise AssertionError("object serialization did not fail")
        except TypeError:
            pass
        assert not q.exists()
        if q.parent.exists():
            assert list(q.parent.iterdir()) == []


def _run_cli(args, cwd, timeout=20):
    env = os.environ.copy()
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return subprocess.run(
        [sys.executable, "-m", "jobrunner"] + args,
        cwd=str(cwd), env=env, capture_output=True, text=True, timeout=timeout,
    )


def check_cli_basic():
    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        cp = td / "cp.jsonl"
        jobs = td / "jobs.json"
        _write(jobs, json.dumps([
            {"id": "ok1", "payload": "x"},
            {"id": "ok2", "payload": 2},
        ]))
        r = _run_cli(["--jobs-file", str(jobs), "--checkpoint", str(cp),
                      "--max-workers", "2", "--retries", "1"], td)
        assert r.returncode == 0, (r.returncode, r.stderr)
        assert r.stdout == "" and "Traceback" not in r.stderr, (r.stdout, r.stderr)
        lines = [json.loads(ln) for ln in cp.read_text(encoding="utf-8").splitlines() if ln.strip()]
        assert len(lines) == 2, lines
        by = {e["job_id"]: e for e in lines}
        assert by["ok1"]["status"] == "done" and by["ok1"]["attempts"] == 1
        assert by["ok2"]["status"] == "done" and by["ok2"]["attempts"] == 1

        # Skip done jobs on rerun: ok1 not re-appended, ok2 preserved, ok3 appended.
        _write(jobs, json.dumps([
            {"id": "ok1", "payload": "x"},
            {"id": "ok3", "payload": 3},
        ]))
        r = _run_cli(["--jobs-file", str(jobs), "--checkpoint", str(cp),
                      "--max-workers", "2", "--retries", "1"], td)
        assert r.returncode == 0, (r.returncode, r.stderr)
        lines = [json.loads(ln) for ln in cp.read_text(encoding="utf-8").splitlines() if ln.strip()]
        assert sum(1 for e in lines if e["job_id"] == "ok1") == 1, lines
        assert {e["job_id"] for e in lines} == {"ok1", "ok2", "ok3"}

        # Dead letter => exit 1; dead is retried on rerun, done is not.
        cp2 = td / "cp2.jsonl"
        _write(jobs, json.dumps([
            {"id": "dead1", "permanent": True},
            {"id": "done1", "payload": 1},
        ]))
        args = ["--jobs-file", str(jobs), "--checkpoint", str(cp2),
                "--retries", "2", "--base-backoff", "0", "--max-backoff", "0"]
        r = _run_cli(args, td)
        assert r.returncode == 1, (r.returncode, r.stdout, r.stderr)
        lines = [json.loads(ln) for ln in cp2.read_text(encoding="utf-8").splitlines() if ln.strip()]
        by = {e["job_id"]: e for e in lines}
        assert by["done1"]["status"] == "done" and by["done1"]["attempts"] == 1
        assert by["dead1"]["status"] == "dead" and by["dead1"]["attempts"] == 1
        assert isinstance(by["dead1"].get("error"), str) and by["dead1"]["error"]
        r = _run_cli(args, td)
        assert r.returncode == 1, (r.returncode, r.stderr)
        lines = [json.loads(ln) for ln in cp2.read_text(encoding="utf-8").splitlines() if ln.strip()]
        assert sum(1 for e in lines if e["job_id"] == "done1") == 1, lines
        assert sum(1 for e in lines if e["job_id"] == "dead1" and e["status"] == "dead") == 2, lines

        # Invalid inputs => exit 2, no traceback, no stdout.
        bad_json = td / "bad.json"
        _write(bad_json, "{not json")
        bad_shape = td / "shape.json"
        _write(bad_shape, json.dumps({"jobs": []}))
        dup = td / "dup.json"
        _write(dup, json.dumps([{"id": "x"}, {"id": "x"}]))
        noid = td / "noid.json"
        _write(noid, json.dumps([{"payload": 1}]))
        for bad_args in [
            ["--jobs-file", str(td / "missing.json"), "--checkpoint", str(cp)],
            ["--jobs-file", str(bad_json), "--checkpoint", str(cp)],
            ["--jobs-file", str(bad_shape), "--checkpoint", str(cp)],
            ["--jobs-file", str(dup), "--checkpoint", str(cp)],
            ["--jobs-file", str(noid), "--checkpoint", str(cp)],
            ["--jobs-file", str(jobs), "--checkpoint", str(cp), "--max-workers", "0"],
            ["--jobs-file", str(jobs), "--checkpoint", str(cp), "--retries", "-1"],
            ["--jobs-file", str(jobs)],
        ]:
            r = _run_cli(bad_args, td)
            assert r.returncode == 2, (bad_args, r.returncode, r.stdout, r.stderr)
            assert r.stdout == "", (bad_args, r.stdout)
            assert "Traceback" not in r.stderr, (bad_args, r.stderr)

        # Malformed complete checkpoint line => exit 2.
        cpbad = td / "cpbad.jsonl"
        _write(cpbad, '{"job_id":"a","status":"done"}\nbroken-line\n{"job_id":"b","status":"done"}\n')
        _write(jobs, json.dumps([{"id": "ok9", "payload": 9}]))
        r = _run_cli(["--jobs-file", str(jobs), "--checkpoint", str(cpbad)], td)
        assert r.returncode == 2, (r.returncode, r.stderr)

        # Truncated tail is ignored then repaired on append, preserving old done.
        cptrunc = td / "cptrunc.jsonl"
        _write(cptrunc, '{"job_id":"already","status":"done"}\n{"job_id":"par')
        _write(jobs, json.dumps([
            {"id": "already", "payload": "old"},
            {"id": "fresh", "payload": "new"},
        ]))
        r = _run_cli(["--jobs-file", str(jobs), "--checkpoint", str(cptrunc)], td)
        assert r.returncode == 0, (r.returncode, r.stderr)
        raw = cptrunc.read_text(encoding="utf-8")
        lines = [json.loads(ln) for ln in raw.splitlines() if ln.strip()]
        assert [e["job_id"] for e in lines] == ["already", "fresh"], lines
        assert raw.endswith("\n")


def check_cli_parallel_retries():
    import jobrunner.runner as runner
    from jobrunner import cli as cli_mod

    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        jobs = td / "jobs.json"
        cp = td / "cp.jsonl"

        # True concurrency / max_workers via CLI main with barrier-patched execute_job.
        _write(jobs, json.dumps([{"id": f"p{i}", "payload": i} for i in range(9)]))
        original = runner.execute_job
        barrier = threading.Barrier(3)
        state = {"active": 0, "max": 0}
        lock = threading.Lock()

        def patched(job, attempt):
            with lock:
                state["active"] += 1
                state["max"] = max(state["max"], state["active"])
            try:
                barrier.wait(timeout=1.5)
                return job["payload"]
            finally:
                with lock:
                    state["active"] -= 1

        runner.execute_job = patched
        try:
            rc = cli_mod.main([
                "--jobs-file", str(jobs), "--checkpoint", str(cp),
                "--max-workers", "3", "--retries", "0",
            ])
        finally:
            runner.execute_job = original
        assert rc == 0, rc
        assert state["max"] == 3, state["max"]
        lines = [json.loads(ln) for ln in cp.read_text(encoding="utf-8").splitlines() if ln.strip()]
        assert len(lines) == 9 and all(e["status"] == "done" for e in lines), lines

        # CLI retries and attempts via patched sleep.
        cp2 = td / "cp2.jsonl"
        retry_jobs = td / "retry_jobs.json"
        _write(retry_jobs, json.dumps([
            {"id": "r1", "payload": "ok", "fail_times": 1},
            {"id": "r2", "payload": "no", "fail_times": 9},
            {"id": "r3", "permanent": True},
        ]))
        real_sleep = time.sleep
        sleeps = []
        time.sleep = lambda d: sleeps.append(d)
        try:
            rc = cli_mod.main([
                "--jobs-file", str(retry_jobs), "--checkpoint", str(cp2),
                "--max-workers", "2", "--retries", "2",
                "--base-backoff", "0.1", "--max-backoff", "0.15",
            ])
        finally:
            time.sleep = real_sleep
        assert rc == 1, rc
        events = [json.loads(ln) for ln in cp2.read_text(encoding="utf-8").splitlines() if ln.strip()]
        by = {e["job_id"]: e for e in events}
        assert set(by) == {"r1", "r2", "r3"}, by
        assert by["r1"]["status"] == "done" and by["r1"]["attempts"] == 2, by["r1"]
        assert by["r2"]["status"] == "dead" and by["r2"]["attempts"] == 3, by["r2"]
        assert isinstance(by["r2"].get("error"), str) and by["r2"]["error"]
        assert by["r3"]["status"] == "dead" and by["r3"]["attempts"] == 1, by["r3"]
        # r1 has 1 retry (0.1), r2 has 2 retries (0.1, 0.15), r3 none.
        assert sorted(sleeps) == [0.1, 0.1, 0.15], sleeps


CHECKS = {
    "queue_threadsafe": check_queue_threadsafe,
    "stress": check_run_batch_stress,
    "barrier": check_barrier_parallelism,
    "retries": check_retries_backoff,
    "checkpoint_load": check_checkpoint_load,
    "checkpoint_append": check_checkpoint_append,
    "snapshot": check_snapshot_atomic,
    "cli_basic": check_cli_basic,
    "cli_parallel_retries": check_cli_parallel_retries,
}


def main():
    name = sys.argv[1]
    try:
        CHECKS[name]()
    except Exception:
        traceback.print_exc()
        return 1
    print("OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
'''


def _run(cmd, *, cwd=None, env=None, timeout=30):
    try:
        return subprocess.run(
            cmd,
            cwd=str(cwd) if cwd is not None else None,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )
    except subprocess.TimeoutExpired as exc:
        class _R:
            returncode = 124
            stdout = (exc.stdout or "") if isinstance(exc.stdout, str) else ""
            stderr = f"timeout after {timeout}s: {exc.stderr or ''}"
        return _R()


def _tail(text: str, n: int = 1200) -> str:
    text = (text or "").strip()
    return text if len(text) <= n else text[-n:]


def _base_env(work: Path, extra: dict | None = None) -> dict:
    env = os.environ.copy()
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONPATH"] = str(work)
    env["TZ"] = "UTC"
    env["LC_ALL"] = "C.UTF-8"
    if extra:
        env.update(extra)
    return env


def _protected_ok(work: Path, meta: dict) -> tuple[bool, str]:
    protected = meta.get("protected") or {}
    problems = []
    for rel, expected in sorted(protected.items()):
        p = work / rel
        if not p.is_file():
            problems.append(f"missing {rel}")
            continue
        actual = hashlib.sha256(p.read_bytes()).hexdigest()
        if actual != expected:
            problems.append(f"modified {rel}")
    if problems:
        return False, "; ".join(problems[:8])
    return True, f"{len(protected)} protected files unchanged"


def _run_visible(work: Path, pristine: Path) -> tuple[bool, str]:
    env = _base_env(work)
    with tempfile.TemporaryDirectory(prefix="t9vis-") as td:
        results = []
        for run_no in (1, 2):
            r = _run(
                [sys.executable, "-m", "unittest", "discover",
                 "-s", str(pristine / "tests"), "-p", "test_*.py", "-v"],
                cwd=td, env=env, timeout=45,
            )
            if r.returncode != 0:
                return False, f"run {run_no} rc={r.returncode}: {_tail(r.stderr + r.stdout)}"
            results.append(r.stderr + r.stdout)
        return True, "visible suite passed twice"


def _run_hidden(work: Path, hidden_path: Path, name: str, timeout: int = 30) -> tuple[bool, str]:
    env = _base_env(work)
    with tempfile.TemporaryDirectory(prefix="t9h-") as td:
        r = _run([sys.executable, str(hidden_path), name], cwd=td, env=env, timeout=timeout)
    if r.returncode == 0 and "OK" in (r.stdout or ""):
        return True, "hidden check passed"
    detail = _tail((r.stderr or "") + "\n" + (r.stdout or ""))
    return False, f"rc={r.returncode}: {detail}"


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    work = Path(work)
    pristine = Path(pristine)
    meta = meta or {}
    specs = [
        ("protected_files", 1, True),
        ("visible_tests", 2, True),
        ("queue_threadsafe", 2, True),
        ("run_batch_stress", 3, True),
        ("barrier_parallelism", 2, True),
        ("retries_backoff", 3, True),
        ("checkpoint_load", 2, True),
        ("checkpoint_append", 2, True),
        ("snapshot_atomic", 2, True),
        ("cli_basic", 2, True),
        ("cli_max_workers_retries", 2, True),
    ]
    results = []

    def add(cid, weight, mandatory, ok, detail):
        results.append({
            "id": cid, "weight": weight, "ok": bool(ok),
            "mandatory": bool(mandatory), "detail": str(detail)[:2000],
        })

    # protected files
    try:
        ok, detail = _protected_ok(work, meta)
    except Exception as exc:
        ok, detail = False, f"protected check error: {exc}"
    add("protected_files", 1, True, ok, detail)

    # visible suite twice
    try:
        ok, detail = _run_visible(work, pristine)
    except Exception as exc:
        ok, detail = False, f"visible check error: {exc}"
    add("visible_tests", 2, True, ok, detail)

    hidden_names = [
        ("queue_threadsafe", "queue_threadsafe", 2, 25),
        ("run_batch_stress", "stress", 3, 30),
        ("barrier_parallelism", "barrier", 2, 20),
        ("retries_backoff", "retries", 3, 25),
        ("checkpoint_load", "checkpoint_load", 2, 20),
        ("checkpoint_append", "checkpoint_append", 2, 25),
        ("snapshot_atomic", "snapshot", 2, 20),
        ("cli_basic", "cli_basic", 2, 35),
        ("cli_max_workers_retries", "cli_parallel_retries", 2, 25),
    ]
    try:
        with tempfile.TemporaryDirectory(prefix="t9hidden-") as td:
            hp = Path(td) / "hidden_t9.py"
            hp.write_text(HIDDEN_TESTS, encoding="utf-8")
            for cid, hname, weight, timeout in hidden_names:
                try:
                    ok, detail = _run_hidden(work, hp, hname, timeout=timeout)
                except Exception as exc:
                    ok, detail = False, f"hidden runner error: {exc}"
                add(cid, weight, True, ok, detail)
    except Exception as exc:
        for cid, _hname, weight, _timeout in hidden_names:
            if not any(r["id"] == cid for r in results):
                add(cid, weight, True, False, f"hidden harness error: {exc}")
    return results
