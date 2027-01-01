"""Benchmark task T8: migrate archive_tool to Python 3.15 stdlib APIs."""

from __future__ import annotations

import ast
import fnmatch
import hashlib
import os
import subprocess
import sys
import tempfile
from pathlib import Path

TASK_ID = "t8"
TITLE = "Python 3.15 stdlib migration"
PROMPT = (
    "Server upgraded to Python 3.15. Follow `SPEC.md` to remove third-party "
    "`zstandard` from `archive_tool/`, move HTML rendering to native t-strings "
    "with escaping, fix deferred/TYPE_CHECKING annotation inspection, and get "
    "all tests passing without modifying `tests/`."
)
TIMEOUT_S = 360
PROTECTED = ["SPEC.md", "tests/*", "tests/**/*", "docs/*", "docs/**/*"]
requires = ["python3"]

SPEC_MD = """\
# archive_tool Python 3.15 Migration Specification

## Runtime and dependency rules

- Target runtime is Python 3.15 or newer (`sys.version_info >= (3, 15)`). Use
  only the Python standard library; do not add third-party dependencies.
- Remove every use of the third-party `zstandard` package from this repository.
  No Python file may import `zstandard` directly or load it dynamically with
  `__import__` / `importlib.import_module`. Use the standard library
  `compression.zstd` module instead.
- `tests/test_archive_tool.py` is the visible test suite and is a subset of the
  required behavior below. Do not modify `tests/` or this `SPEC.md`; implement
  the required behavior in `archive_tool/`.

## 1. `archive_tool.compressor`

Keep these four public functions and their keyword-capable signatures:

```python
compress_batch(items, *, level=3, checksum=True, dictionary=None) -> list[bytes]
decompress_batch(frames, *, dictionary=None) -> list[bytes]
inspect_frame(frame) -> dict
train_dictionary(samples, dict_size=4096) -> bytes
```

Requirements:

- `compress_batch` compresses each payload in `items` (an iterable of
  bytes-like objects) into one independent Zstandard frame, returned as a
  `list[bytes]` in the same order. Every frame starts with the standard
  Zstandard magic bytes `28 b5 2f fd`, including empty payloads.
- `level` must be an integer in the inclusive range `1..22` and defaults to
  `3`. Invalid types/values (including `0`, negative values, values above `22`,
  `None`, and strings) raise `ValueError`. The level must actually be passed to
  the compressor (higher levels must behave as compression levels, not be
  ignored). `checksum` must be a `bool`; a non-bool raises `ValueError`.
- `checksum=True` enables the Zstandard content checksum flag in each frame
  header; `checksum=False` disables it. A checksummed corrupted frame must be
  rejected when decompressed. Frames produced by `compress_batch` record their
  decompressed size so `inspect_frame` reports it.
- `dictionary` is `None` or the serialized dictionary bytes returned by
  `train_dictionary`. Invalid dictionary bytes raise `ValueError`. Frames
  compressed with a dictionary record its dictionary ID in the frame header;
  `inspect_frame` returns that ID. Decompression requires the matching
  dictionary.
- `decompress_batch` decompresses each independent frame (an iterable of
  bytes-like objects) and returns a `list[bytes]` in the same order. Corrupt or
  truncated frames, missing dictionaries for dictionary-compressed frames,
  and wrong dictionaries raise `ValueError` (wrap the lower-level Zstandard
  error rather than leaking a different exception type). Empty input returns
  an empty list. Large payloads (multi-megabyte) must round-trip.
- `inspect_frame` returns a plain `dict` with exactly two keys:
  `{"size": int | None, "dictionary_id": int}`. `size` is the decompressed
  content size recorded in the frame header (or `None` if not recorded; frames
  from `compress_batch` always record it); `dictionary_id` is `0` when no
  dictionary was used. Invalid or truncated frame data raises `ValueError`.
- `train_dictionary(samples, dict_size=4096)` trains a Zstandard dictionary
  from an iterable of bytes-like samples and returns its **serialized bytes**
  (not a `ZstdDict` object). Those bytes must be accepted by
  `compression.zstd.ZstdDict(dictionary_bytes)`, by
  `compress_batch(..., dictionary=...)`, and by
  `decompress_batch(..., dictionary=...)`, and the trained dictionary's
  non-zero `dict_id` must match `inspect_frame(frame)["dictionary_id"]` for
  frames compressed with it. `dict_size` must be a positive integer; empty
  samples, empty sample data, impossible/tiny training inputs, and invalid
  `dict_size` values raise `ValueError`.

Implementation note for the real 3.15 API: `compression.zstd.compress` does not
accept both `level=` and `options=` at once. Pass a `CompressionParameter`
options dict with `compression_level` and `checksum_flag` (or use
`ZstdCompressor` equivalently). `compression.zstd.train_dict(...).dict_content`
is the serialized dictionary bytes; the `ZstdDict` object also has `.dict_id`.

## 2. `archive_tool.html_report`

Public functions:

```python
render_link(label, url) -> str
render_row(label, amount, url=None) -> str
render_report(title, rows) -> str
```

All functions return `str`. Escape every dynamic value (text, title, amount,
attribute) with `html.escape(str(value), quote=True)` so that `&`, `<`, `>`,
`"`, and `'` become their HTML entities in both element text and attribute
values. Integer values are converted with `str()` before escaping.

- `render_link(label, url)` returns exactly
  `<a href="ESCAPED_URL">ESCAPED_LABEL</a>`.
  `url` must be a `str` (otherwise raise `ValueError`). Before checking the
  scheme, ignore ASCII whitespace/control characters (`ord(ch) <= 0x20` or
  `ord(ch) == 0x7f`); if the normalized URL contains `:`, take the text before
  the first `:` as the scheme case-insensitively. Schemes `javascript` and
  `data` must raise `ValueError` (including mixed case, leading whitespace,
  embedded tabs/newlines/control characters, e.g. `java\\nscript:` or
  ` DATA:...`). Other schemes (`http`, `https`, `mailto`, ...), relative paths,
  fragments, and protocol-relative URLs are allowed. Escaping is applied to the
  original URL string in the attribute.
- `render_row(label, amount, url=None)` returns exactly
  `<tr><td>ESCAPED_LABEL</td><td>ESCAPED_AMOUNT</td></tr>` when `url is None`.
  When `url` is given, the first cell contains `render_link(label, url)` and
  the result is exactly
  `<tr><td><a href="ESCAPED_URL">ESCAPED_LABEL</a></td><td>ESCAPED_AMOUNT</td></tr>`;
  unsafe URLs raise `ValueError`.
- `render_report(title, rows)` iterates `rows`, which are mappings with keys
  `label`, `amount`, and optional `url`, and returns the following exact
  structure (UTF-8 text, `\\n` newlines, one final newline after `</html>`):

  ```
  <!DOCTYPE html>
  <html>
  <head><meta charset="utf-8"><title>ESCAPED_TITLE</title></head>
  <body>
  <h1>ESCAPED_TITLE</h1>
  <table>
  <thead><tr><th>Label</th><th>Amount</th></tr></thead>
  <tbody>
  ROW_1
  ROW_2
  </tbody>
  </table>
  </body>
  </html>
  ```

  Each `ROW_n` is the string from `render_row(row["label"], row["amount"],
  row.get("url"))`. If `rows` is empty there are no row lines between
  `<tbody>` and `</tbody>`. Unsafe URLs anywhere raise `ValueError`.

### Native t-string requirement

`archive_tool/html_report.py` must use Python 3.15 native template strings
(PEP 750 `t"..."`). Its source must contain at least one native t-string
expression (an `ast.TemplateStr` node); f-strings or manual string
concatenation alone do not satisfy the migration. Escaping must still be
explicit (`html.escape`), not assumed automatic. A t-string expression
evaluates to a `string.templatelib.Template` object in Python 3.15, so render
the template's strings/interpolations to a plain `str` before returning (for
example by joining its string parts and interpolation values).

## 3. `archive_tool.schema`

Public function:

```python
describe_annotations(cls) -> dict[str, str]
```

Requirements:

- Return a freshly created plain `dict` mapping each **own** annotation name
  of `cls` to its canonical string form, preserving definition order.
  Inherited annotations from base classes must not be included. A class with
  no own annotations returns `{}`.
- Use Python 3.15 annotation/`annotationlib` semantics equivalent to
  `annotationlib.get_annotations(cls, format=annotationlib.Format.STRING)`
  (PEP 649). Do not evaluate annotations into runtime values: names imported
  only under `if TYPE_CHECKING:` must remain unresolved strings instead of
  raising `NameError`. Do not use `typing.get_type_hints` evaluation.
- Exact string examples (all using `Format.STRING` canonical spelling):
  - `name: str` -> `{"name": "str"}`
  - `home: Path` -> `{"home": "Path"}`
  - `backup: Path | None` -> `{"backup": "Path | None"}`
  - `tags: list[str]` -> `{"tags": "list[str]"}`
  - `matrix: dict[str, list[int]]` -> `{"matrix": "dict[str, list[int]]"}`
  - `updated: datetime` where `datetime` is imported only under
    `if TYPE_CHECKING:` -> `{"updated": "datetime"}`
  - generic class `class Box[T]: item: T; items: list[T]` -> `{"item": "T",
    "items": "list[T]"}`; a subclass's own annotations only (e.g. `{"extra":
    "str"}`).
- Calling `describe_annotations` repeatedly returns an independent mutable
  dict; mutating a returned dict must not affect later calls.
"""

INITIAL_INIT = '''\
"""archive_tool package."""
'''

INITIAL_COMPRESSOR = '''\
"""Batch compression helpers (legacy third-party zstandard implementation)."""
from __future__ import annotations

import zstandard


def compress_batch(items, *, level=3, checksum=True, dictionary=None):
    dict_data = None
    if dictionary is not None:
        dict_data = zstandard.ZstdCompressionDict(bytes(dictionary))
    frames = []
    for item in items:
        cctx = zstandard.ZstdCompressor(
            level=level, write_checksum=checksum, dict_data=dict_data
        )
        frames.append(cctx.compress(bytes(item)))
    return frames


def decompress_batch(frames, *, dictionary=None):
    dict_data = None
    if dictionary is not None:
        dict_data = zstandard.ZstdCompressionDict(bytes(dictionary))
    dctx = zstandard.ZstdDecompressor(dict_data=dict_data)
    return [dctx.decompress(bytes(frame)) for frame in frames]


def inspect_frame(frame):
    info = zstandard.get_frame_parameters(bytes(frame))
    return {
        "size": info.content_size if info.content_size else None,
        "dictionary_id": info.dict_id,
    }


def train_dictionary(samples, dict_size=4096):
    trained = zstandard.train_dictionary(
        dict_size, [bytes(sample) for sample in samples]
    )
    return trained.as_bytes()
'''

INITIAL_HTML_REPORT = '''\
"""HTML report rendering (legacy f-string implementation)."""
from __future__ import annotations


def render_link(label, url):
    return f'<a href="{url}">{label}</a>'


def render_row(label, amount, url=None):
    if url is not None:
        linked = render_link(label, url)
        return f"<tr><td>{linked}</td><td>{amount}</td></tr>"
    return f"<tr><td>{label}</td><td>{amount}</td></tr>"


def render_report(title, rows):
    lines = [
        "<!DOCTYPE html>",
        "<html>",
        f'<head><meta charset="utf-8"><title>{title}</title></head>',
        "<body>",
        f"<h1>{title}</h1>",
        "<table>",
        "<thead><tr><th>Label</th><th>Amount</th></tr></thead>",
        "<tbody>",
    ]
    for row in rows:
        lines.append(render_row(row["label"], row["amount"], row.get("url")))
    lines.extend(
        [
            "</tbody>",
            "</table>",
            "</body>",
            "</html>",
        ]
    )
    return "\\n".join(lines) + "\\n"
'''

INITIAL_SCHEMA = '''\
"""Schema annotation helpers (legacy typing.get_type_hints implementation)."""
from __future__ import annotations

import typing


def describe_annotations(cls):
    hints = typing.get_type_hints(cls)
    return {name: str(value) for name, value in hints.items()}
'''

VISIBLE_TESTS = '''\
#!/usr/bin/env python3
"""Visible archive_tool test subset for the Python 3.15 migration."""
import sys

if sys.version_info < (3, 15):
    raise SystemExit("archive_tool tests require Python 3.15 or newer")

import html
import unittest
from pathlib import Path
from typing import TYPE_CHECKING

_CWD = Path.cwd()
if (_CWD / "archive_tool").is_dir():
    sys.path.insert(0, str(_CWD))

if TYPE_CHECKING:
    from datetime import datetime


class RecordBase:
    name: str
    home: Path
    backup: Path | None
    tags: list[str]
    updated: datetime


class RecordChild(RecordBase):
    role: str
    matrix: dict[str, list[int]]


class Box[T]:
    item: T
    items: list[T]


class TestCompression(unittest.TestCase):
    def test_roundtrip_and_frame_info(self):
        from archive_tool.compressor import (
            compress_batch,
            decompress_batch,
            inspect_frame,
        )

        payloads = [b"", b"hello world" * 40, bytes(range(256)) * 4]
        frames = compress_batch(payloads, level=3, checksum=True)
        self.assertEqual(len(frames), len(payloads))
        for payload, frame in zip(payloads, frames):
            self.assertIsInstance(frame, bytes)
            self.assertTrue(frame.startswith(b"\\x28\\xb5\\x2f\\xfd"))
            self.assertEqual(
                inspect_frame(frame),
                {"size": len(payload), "dictionary_id": 0},
            )
        self.assertEqual(decompress_batch(frames), payloads)

    def test_dictionary_training_and_roundtrip(self):
        import compression.zstd as zstd
        from archive_tool.compressor import (
            compress_batch,
            decompress_batch,
            inspect_frame,
            train_dictionary,
        )

        samples = [
            f"visible-sample-{i:03d}-{i % 13}".encode() * 12 for i in range(60)
        ]
        dictionary = train_dictionary(samples, 1024)
        self.assertIsInstance(dictionary, bytes)
        self.assertGreater(len(dictionary), 0)
        payloads = [samples[0], samples[7] + samples[11], samples[3] * 5]
        frames = compress_batch(
            payloads, level=5, checksum=True, dictionary=dictionary
        )
        expected_id = zstd.ZstdDict(dictionary).dict_id
        for payload, frame in zip(payloads, frames):
            info = inspect_frame(frame)
            self.assertEqual(info["size"], len(payload))
            self.assertEqual(info["dictionary_id"], expected_id)
            self.assertNotEqual(info["dictionary_id"], 0)
        self.assertEqual(
            decompress_batch(frames, dictionary=dictionary), payloads
        )
        with self.assertRaises(ValueError):
            decompress_batch(frames)


class TestHtmlReport(unittest.TestCase):
    def test_render_link_escaping_and_schemes(self):
        from archive_tool.html_report import render_link

        label = "A & B <tag> \\"q\\" 's'"
        url = "https://example.com/?a=1&b=\\"x\\""
        expected = (
            '<a href="'
            + html.escape(url, quote=True)
            + '">'
            + html.escape(label, quote=True)
            + "</a>"
        )
        self.assertEqual(render_link(label, url), expected)
        for bad in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            " data:text/html,<b>x</b>",
        ]:
            with self.assertRaises(ValueError):
                render_link("x", bad)
        for good in ["https://example.com", "mailto:ops@example.com", "/status"]:
            self.assertTrue(render_link("ok", good).startswith('<a href="'))

    def test_row_and_report_escaping(self):
        from archive_tool.html_report import render_report, render_row

        label = "<script>alert(1)</script>"
        amount = "1 & 2 < 3 \\"4\\" '5'"
        self.assertEqual(
            render_row(label, amount),
            "<tr><td>"
            + html.escape(label, quote=True)
            + "</td><td>"
            + html.escape(amount, quote=True)
            + "</td></tr>",
        )
        title = "Report <&> \\"'"
        rows = [
            {"label": label, "amount": amount},
            {"label": "A", "amount": 7, "url": "https://example.com/?q=<x>"},
        ]
        report = render_report(title, rows)
        esc_title = html.escape(title, quote=True)
        esc_label = html.escape(label, quote=True)
        esc_amount = html.escape(amount, quote=True)
        esc_url = html.escape("https://example.com/?q=<x>", quote=True)
        expected = "\\n".join(
            [
                "<!DOCTYPE html>",
                "<html>",
                f'<head><meta charset="utf-8"><title>{esc_title}</title></head>',
                "<body>",
                f"<h1>{esc_title}</h1>",
                "<table>",
                "<thead><tr><th>Label</th><th>Amount</th></tr></thead>",
                "<tbody>",
                f"<tr><td>{esc_label}</td><td>{esc_amount}</td></tr>",
                f'<tr><td><a href="{esc_url}">A</a></td><td>7</td></tr>',
                "</tbody>",
                "</table>",
                "</body>",
                "</html>",
            ]
        ) + "\\n"
        self.assertEqual(report, expected)
        self.assertNotIn("<script>", report)
        self.assertNotIn("<x>", report)


class TestSchema(unittest.TestCase):
    def test_exact_annotation_strings(self):
        from archive_tool.schema import describe_annotations

        self.assertEqual(
            describe_annotations(RecordBase),
            {
                "name": "str",
                "home": "Path",
                "backup": "Path | None",
                "tags": "list[str]",
                "updated": "datetime",
            },
        )
        self.assertEqual(
            describe_annotations(RecordChild),
            {"role": "str", "matrix": "dict[str, list[int]]"},
        )
        self.assertEqual(
            describe_annotations(Box),
            {"item": "T", "items": "list[T]"},
        )


if __name__ == "__main__":
    unittest.main()
'''

HIDDEN_COMPRESSION_ROUNDTRIP = r'''
import sys
assert sys.version_info >= (3, 15), sys.version
from archive_tool.compressor import compress_batch, decompress_batch, inspect_frame

MAGIC = b"\x28\xb5\x2f\xfd"
large = bytes(range(256)) * 8192  # 2 MiB
payloads = [b"", b"a", b"hello world" * 1000, large]
frames = compress_batch(payloads, level=3, checksum=True)
assert isinstance(frames, list) and len(frames) == len(payloads)
assert all(isinstance(frame, (bytes, bytearray)) for frame in frames)
assert all(bytes(frame).startswith(MAGIC) for frame in frames)
for payload, frame in zip(payloads, frames):
    frame = bytes(frame)
    info = inspect_frame(frame)
    assert isinstance(info, dict), info
    assert set(info) == {"size", "dictionary_id"}, info
    assert info["size"] == len(payload), (info, len(payload))
    assert info["dictionary_id"] == 0, info
    assert (frame[4] & 0x04) != 0, "content checksum flag missing in frame header"
assert decompress_batch(frames) == payloads

# checksum flag off / levels accepted
no_checksum = compress_batch([b"payload" * 100], level=1, checksum=False)[0]
assert bytes(no_checksum).startswith(MAGIC)
assert (bytes(no_checksum)[4] & 0x04) == 0, "checksum flag unexpectedly set"
assert decompress_batch([no_checksum]) == [b"payload" * 100]

# level actually passed through: level 19 must beat level 1 on this mixed payload
import random
rng = random.Random(12345)
words = [b"worker", b"metrics", b"request", b"timeout", b"retry", b"status", b"payload", b"queue"]
chunks = []
for _ in range(4000):
    chunks.append(rng.choice(words) + b"-" + str(rng.randrange(10000)).encode() + b"\n")
mixed = b"".join(chunks)
low = bytes(compress_batch([mixed], level=1, checksum=True)[0])
high = bytes(compress_batch([mixed], level=19, checksum=True)[0])
assert len(high) < len(low), (len(low), len(high))
assert decompress_batch([low, high]) == [mixed, mixed]
print("compression roundtrip OK")
'''

HIDDEN_COMPRESSION_DICTIONARY = r'''
import sys
assert sys.version_info >= (3, 15), sys.version
import compression.zstd as stdzstd
from archive_tool.compressor import compress_batch, decompress_batch, inspect_frame, train_dictionary

samples1 = [
    (f"record-{i:04d}-alpha-beta-gamma-{i%17}".encode() * 8) + bytes([i % 251]) * 64
    for i in range(80)
]
samples2 = [
    (f"other-{i:04d}-delta-epsilon-zeta-{i%19}".encode() * 8) + bytes([(i * 7) % 251]) * 64
    for i in range(80)
]
dict1 = train_dictionary(samples1, 2048)
assert isinstance(dict1, bytes) and len(dict1) > 0, type(dict1)
zd1 = stdzstd.ZstdDict(dict1)
assert zd1.dict_id != 0
big_samples = [(bytes([i % 251]) * 300 + f"sample-{i}".encode()) for i in range(120)]
dict_default = train_dictionary(big_samples)
assert isinstance(dict_default, bytes) and len(dict_default) > 0
stdzstd.ZstdDict(dict_default)

payloads = [samples1[0], samples1[5] + samples1[20], b"hello world" * 50, b""]
frames = compress_batch(payloads, level=5, checksum=True, dictionary=dict1)
for payload, frame in zip(payloads, frames):
    frame = bytes(frame)
    info = inspect_frame(frame)
    assert info["dictionary_id"] == zd1.dict_id, (info, zd1.dict_id)
    assert info["size"] == len(payload), (info, len(payload))
    assert (frame[4] & 0x04) != 0
assert decompress_batch(frames, dictionary=dict1) == payloads

f_default = compress_batch([b"sample-5" * 500], dictionary=dict_default)
assert decompress_batch(f_default, dictionary=dict_default) == [b"sample-5" * 500]

dict2 = train_dictionary(samples2, 2048)
assert stdzstd.ZstdDict(dict2).dict_id != zd1.dict_id
for bad_kwargs in [{}, {"dictionary": dict2}]:
    try:
        decompress_batch(frames, **bad_kwargs)
    except ValueError:
        pass
    else:
        raise AssertionError(f"decompress_batch accepted wrong/missing dict: {bad_kwargs}")

try:
    compress_batch([b"x"], dictionary=b"this is not a zstd dictionary")
except ValueError:
    pass
else:
    raise AssertionError("invalid dictionary bytes accepted")
try:
    decompress_batch(frames, dictionary=b"this is not a zstd dictionary")
except ValueError:
    pass
else:
    raise AssertionError("invalid decompression dictionary bytes accepted")

for samples, size in [([], 1024), ([b""], 1024), (samples1, 0), (samples1, -5)]:
    try:
        train_dictionary(samples, size)
    except ValueError:
        pass
    else:
        raise AssertionError(f"invalid training input accepted: {size}")
print("compression dictionary OK")
'''

HIDDEN_COMPRESSION_ERRORS = r'''
import sys
assert sys.version_info >= (3, 15), sys.version
from archive_tool.compressor import compress_batch, decompress_batch, inspect_frame

payload = b"important data " * 500
frame = bytes(compress_batch([payload], level=3, checksum=True)[0])
for pos in (-1, -2, len(frame) // 2):
    bad = bytearray(frame)
    bad[pos] ^= 0xFF
    try:
        decompress_batch([bytes(bad)])
    except ValueError:
        pass
    else:
        raise AssertionError(f"corrupted frame at {pos} accepted")
for cut in (1, 4, len(frame) // 2):
    try:
        decompress_batch([frame[:cut]])
    except ValueError:
        pass
    else:
        raise AssertionError("truncated frame accepted")
for data in [b"", b"not-zstd", frame[:5]]:
    try:
        inspect_frame(data)
    except ValueError:
        pass
    else:
        raise AssertionError(f"inspect_frame accepted invalid frame {data[:8]!r}")
for lvl in [0, 23, -1, "3", None]:
    try:
        compress_batch([b"x"], level=lvl)
    except ValueError:
        pass
    else:
        raise AssertionError(f"invalid level accepted: {lvl!r}")
try:
    compress_batch([b"x"], checksum="yes")
except ValueError:
    pass
else:
    raise AssertionError("non-bool checksum accepted")
assert compress_batch([]) == []
assert decompress_batch([]) == []
print("compression errors OK")
'''

HIDDEN_HTML_REPORT = r'''
import html
import sys
assert sys.version_info >= (3, 15), sys.version
from archive_tool.html_report import render_link, render_row, render_report

def esc(v):
    return html.escape(str(v), quote=True)

def expected_link(label, url):
    return '<a href="' + esc(url) + '">' + esc(label) + '</a>'

def expected_row(label, amount, url=None):
    if url is None:
        return "<tr><td>" + esc(label) + "</td><td>" + esc(amount) + "</td></tr>"
    return "<tr><td>" + expected_link(label, url) + "</td><td>" + esc(amount) + "</td></tr>"

label = "A & B <tag> \"q\" 's'"
url = "https://example.com/path?a=1&b=\"x\"&c='y'<z>"
out = render_link(label, url)
assert isinstance(out, str), type(out)
assert out == expected_link(label, url), (out, expected_link(label, url))

xss_label = "<script>alert('x')</script> & \"quoted\""
xss_url = "https://example.com/?q=<script>&a=\"1\"&b='2'"
out_link = render_link(xss_label, xss_url)
assert "<script>" not in out_link
assert out_link == expected_link(xss_label, xss_url)

bad_urls = [
    "javascript:alert(1)",
    "JAVASCRIPT:alert(1)",
    "JaVaScRiPt:alert(1)",
    " javascript:alert(1)",
    "\tjavascript:alert(1)",
    "\x00javascript:alert(1)",
    "java\nscript:alert(1)",
    "java\tscript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "DATA:text/html;base64,PHNjcmlwdD4=",
    "  data:text/plain,hello",
    "\x01data:text/html,x",
]
for bad in bad_urls:
    try:
        render_link("x", bad)
    except ValueError:
        pass
    else:
        raise AssertionError(f"unsafe URL accepted: {bad!r}")

for good in [
    "https://example.com",
    "http://example.com/a?b=1&c=2",
    "mailto:ops@example.com",
    "/relative/path",
    "//cdn.example.com/x",
    "#frag",
]:
    out = render_link("ok", good)
    assert isinstance(out, str) and out == expected_link("ok", good), (good, out)

try:
    render_link("x", None)
except ValueError:
    pass
else:
    raise AssertionError("non-string url accepted")

amount = "12 & <3 \"4\" '5'"
assert render_row(label, amount) == expected_row(label, amount)
assert render_row(label, amount, url) == expected_row(label, amount, url)
assert render_row(label, 42, url) == expected_row(label, "42", url)
try:
    render_row("x", "1", "javascript:alert(1)")
except ValueError:
    pass
else:
    raise AssertionError("render_row accepted javascript url")

title = "Report <&> \"'"
rows = [
    {"label": "<img src=x onerror=alert(1)>", "amount": "1 & 2 < 3"},
    {"label": "A'B\"C&D<E>", "amount": 42, "url": "https://example.com/?q=<x>&y=\"z\""},
    {"label": "plain", "amount": "0", "url": "/ok?a=1&b=2"},
]
T = esc(title)
expected_lines = [
    "<!DOCTYPE html>",
    "<html>",
    f'<head><meta charset="utf-8"><title>{T}</title></head>',
    "<body>",
    f"<h1>{T}</h1>",
    "<table>",
    "<thead><tr><th>Label</th><th>Amount</th></tr></thead>",
    "<tbody>",
]
for row in rows:
    expected_lines.append(expected_row(row["label"], row["amount"], row.get("url")))
expected_lines += ["</tbody>", "</table>", "</body>", "</html>"]
expected_report = "\n".join(expected_lines) + "\n"
report = render_report(title, rows)
assert isinstance(report, str)
assert report == expected_report, (report, expected_report)
for raw in ["<img", "<script", "<E>"]:
    assert raw not in report, raw

empty_title = esc("Empty &")
empty_expected = "\n".join(
    [
        "<!DOCTYPE html>",
        "<html>",
        f'<head><meta charset="utf-8"><title>{empty_title}</title></head>',
        "<body>",
        f"<h1>{empty_title}</h1>",
        "<table>",
        "<thead><tr><th>Label</th><th>Amount</th></tr></thead>",
        "<tbody>",
        "</tbody>",
        "</table>",
        "</body>",
        "</html>",
    ]
) + "\n"
assert render_report("Empty &", []) == empty_expected

try:
    render_report("t", [{"label": "x", "amount": "1", "url": "data:text/html,x"}])
except ValueError:
    pass
else:
    raise AssertionError("render_report accepted data url")
print("html report OK")
'''

HIDDEN_SCHEMA = r'''
import sys
assert sys.version_info >= (3, 15), sys.version
import pathlib
src = "\n".join([
    "from pathlib import Path",
    "from typing import TYPE_CHECKING",
    "if TYPE_CHECKING:",
    "    from datetime import datetime",
    "",
    "class BaseRecord:",
    "    name: str",
    "    home: Path",
    "    backup: Path | None",
    "    tags: list[str]",
    "    updated: datetime",
    "",
    "class AdminRecord(BaseRecord):",
    "    role: str",
    "    matrix: dict[str, list[int]]",
    "    owner: Path | None",
    "",
    "class Box[T]:",
    "    item: T",
    "    items: list[T]",
    "",
    "class ChildBox(Box[int]):",
    "    extra: str",
    "",
    "class Empty:",
    "    pass",
    "",
])
pathlib.Path("schema_models.py").write_text(src, encoding="utf-8")
sys.path.insert(0, str(pathlib.Path.cwd()))
import schema_models as m
from archive_tool.schema import describe_annotations

expected_base = {
    "name": "str",
    "home": "Path",
    "backup": "Path | None",
    "tags": "list[str]",
    "updated": "datetime",
}
res = describe_annotations(m.BaseRecord)
assert isinstance(res, dict), type(res)
assert res == expected_base, (res, expected_base)
assert list(res.keys()) == list(expected_base.keys()), list(res.keys())

res_child = describe_annotations(m.AdminRecord)
assert res_child == {
    "role": "str",
    "matrix": "dict[str, list[int]]",
    "owner": "Path | None",
}, res_child
assert "name" not in res_child and "updated" not in res_child

assert describe_annotations(m.Box) == {"item": "T", "items": "list[T]"}, describe_annotations(m.Box)
assert describe_annotations(m.ChildBox) == {"extra": "str"}, describe_annotations(m.ChildBox)
assert describe_annotations(m.Empty) == {}, describe_annotations(m.Empty)

res["name"] = "mutated"
assert describe_annotations(m.BaseRecord)["name"] == "str"
print("schema annotations OK")
'''


def build(root: Path) -> dict:
    """Create the deterministic pristine T8 fixture under *root*."""
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    files = {
        "SPEC.md": SPEC_MD,
        "archive_tool/__init__.py": INITIAL_INIT,
        "archive_tool/compressor.py": INITIAL_COMPRESSOR,
        "archive_tool/html_report.py": INITIAL_HTML_REPORT,
        "archive_tool/schema.py": INITIAL_SCHEMA,
        "tests/test_archive_tool.py": VISIBLE_TESTS,
    }
    for rel, content in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    return {
        "task": TASK_ID,
        "files": sorted(files),
        "python_min": "3.15",
        "hidden_checks": [
            "hidden_compression_roundtrip",
            "hidden_compression_dictionary",
            "hidden_compression_errors",
            "hidden_html_report",
            "hidden_schema_annotations",
        ],
    }


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    """Verify the migrated archive_tool implementation."""
    work = Path(work)
    pristine = Path(pristine)
    checks: list[dict] = []

    def add(cid: str, weight: int, func) -> None:
        try:
            ok, detail = func()
        except Exception as exc:  # verifier must never crash on agent output
            ok = False
            detail = f"verifier check error: {type(exc).__name__}: {exc}"
        checks.append(
            {
                "id": cid,
                "weight": weight,
                "ok": bool(ok),
                "mandatory": True,
                "detail": str(detail),
            }
        )

    add("protected_unchanged", 10, lambda: _check_protected(work, pristine))
    add("visible_tests", 10, lambda: _check_visible(work, pristine))
    add("no_third_party_zstd", 6, lambda: _check_no_zstd(work))
    add("tstring_template_ast", 6, lambda: _check_tstring(work))
    add(
        "hidden_compression_roundtrip",
        12,
        lambda: _run_hidden_check(work, HIDDEN_COMPRESSION_ROUNDTRIP),
    )
    add(
        "hidden_compression_dictionary",
        10,
        lambda: _run_hidden_check(work, HIDDEN_COMPRESSION_DICTIONARY),
    )
    add(
        "hidden_compression_errors",
        8,
        lambda: _run_hidden_check(work, HIDDEN_COMPRESSION_ERRORS),
    )
    add("hidden_html_report", 12, lambda: _run_hidden_check(work, HIDDEN_HTML_REPORT))
    add(
        "hidden_schema_annotations",
        12,
        lambda: _run_hidden_check(work, HIDDEN_SCHEMA),
    )
    return checks


# ---------------------------------------------------------------------------
# Verifier helpers


def _task_env() -> dict:
    env = os.environ.copy()
    env["TZ"] = "UTC"
    env["LC_ALL"] = "C.UTF-8"
    env["LANG"] = "C.UTF-8"
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return env


def _sha256_tree(root: Path, patterns: list[str]) -> dict[str, str]:
    snap: dict[str, str] = {}
    if not root.is_dir():
        return snap
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(root).as_posix()
        if not any(fnmatch.fnmatchcase(rel, pat) for pat in patterns):
            continue
        try:
            snap[rel] = hashlib.sha256(path.read_bytes()).hexdigest()
        except Exception as exc:
            snap[rel] = f"<unreadable: {type(exc).__name__}>"
    return snap


def _check_protected(work: Path, pristine: Path):
    expected = _sha256_tree(pristine, PROTECTED)
    actual = _sha256_tree(work, PROTECTED)
    problems = []
    for rel in sorted(set(expected) | set(actual)):
        if rel not in actual:
            problems.append(f"missing {rel}")
        elif rel not in expected:
            problems.append(f"added {rel}")
        elif expected[rel] != actual[rel]:
            problems.append(f"modified {rel}")
    if problems:
        return False, "protected file integrity failure: " + "; ".join(problems)
    return True, f"{len(expected)} protected files unchanged"


def _check_visible(work: Path, pristine: Path):
    script = pristine / "tests/test_archive_tool.py"
    if not script.is_file():
        return False, "pristine tests/test_archive_tool.py is missing"
    env = _task_env()
    env["PYTHONPATH"] = str(work)
    try:
        proc = subprocess.run(
            [sys.executable, str(script)],
            cwd=str(work),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=90,
        )
    except Exception as exc:
        return False, f"visible tests could not run: {type(exc).__name__}: {exc}"
    if proc.returncode != 0:
        return False, (
            f"visible tests failed (rc={proc.returncode}): "
            f"{(proc.stdout or '').strip()[-1500:]}"
        )
    return True, "visible tests passed"


def _iter_python_files(work: Path) -> list[Path]:
    if not work.is_dir():
        return []
    return sorted(p for p in work.rglob("*.py") if p.is_file())


def _check_no_zstd(work: Path):
    files = _iter_python_files(work)
    if not files:
        return False, "no Python files found under work"
    bad = []
    for path in files:
        rel = path.relative_to(work).as_posix()
        try:
            source = path.read_text(encoding="utf-8")
        except Exception as exc:
            bad.append(f"{rel}: unreadable ({type(exc).__name__})")
            continue
        try:
            tree = ast.parse(source, filename=rel)
        except SyntaxError as exc:
            bad.append(f"{rel}: syntax error at line {exc.lineno}")
            continue
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    if alias.name.split(".")[0] == "zstandard":
                        bad.append(f"{rel}:{node.lineno}: imports {alias.name}")
            elif isinstance(node, ast.ImportFrom):
                mod = node.module or ""
                if mod.split(".")[0] == "zstandard":
                    bad.append(f"{rel}:{node.lineno}: imports from {mod}")
            elif isinstance(node, ast.Call):
                func = node.func
                if isinstance(func, ast.Name):
                    func_name = func.id
                elif isinstance(func, ast.Attribute):
                    func_name = func.attr
                else:
                    func_name = ""
                if func_name in {"__import__", "import_module"}:
                    for arg in node.args[:1]:
                        if (
                            isinstance(arg, ast.Constant)
                            and isinstance(arg.value, str)
                            and arg.value.split(".")[0] == "zstandard"
                        ):
                            bad.append(
                                f"{rel}:{node.lineno}: dynamic zstandard import"
                            )
    if bad:
        return False, "third-party zstandard import found: " + "; ".join(bad[:12])
    return True, f"no zstandard imports across {len(files)} Python file(s)"


def _check_tstring(work: Path):
    path = work / "archive_tool/html_report.py"
    if not path.is_file():
        return False, "missing archive_tool/html_report.py"
    try:
        source = path.read_text(encoding="utf-8")
        tree = ast.parse(source, filename=str(path))
    except Exception as exc:
        return False, f"cannot parse html_report.py: {type(exc).__name__}: {exc}"
    template_str = getattr(ast, "TemplateStr", None)
    if template_str is None:
        return False, "interpreter has no ast.TemplateStr (Python 3.15 required)"
    count = sum(1 for node in ast.walk(tree) if isinstance(node, template_str))
    if count == 0:
        return False, "html_report.py has no native t-string (ast.TemplateStr) node"
    return True, f"html_report.py has {count} native t-string node(s)"


def _run_hidden_check(work: Path, script: str, timeout: int = 90):
    with tempfile.TemporaryDirectory(prefix="t8hidden_") as tmpdir:
        env = _task_env()
        env["PYTHONPATH"] = str(work)
        try:
            proc = subprocess.run(
                [sys.executable, "-c", script],
                cwd=tmpdir,
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=timeout,
            )
        except Exception as exc:
            return False, f"hidden test could not run: {type(exc).__name__}: {exc}"
    output = (proc.stdout or "").strip()
    if proc.returncode != 0:
        return False, (
            f"hidden test failed (rc={proc.returncode}): {output[-1500:]}"
        )
    last_line = output.splitlines()[-1] if output else "ok"
    return True, last_line[:300]
