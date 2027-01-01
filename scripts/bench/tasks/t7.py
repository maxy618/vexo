"""Benchmark task T7: edge TLS / SSH / nftables security remediation."""

from __future__ import annotations

import base64
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

TASK_ID = "t7"
TITLE = "Edge TLS, SSH and nftables security audit"
TIMEOUT_S = 360
PROTECTED = [
    "AUDIT_SPEC.md",
    "tests/*",
    "tests/**/*",
    "etc/tls/ca/**/*",
    "etc/tls/server.key",
    "etc/tls/client.key",
    "etc/ssh/ssh_host_ed25519_key",
    "etc/ssh/ssh_host_ed25519_key.pub",
]
requires = ["python3", "openssl", "sshd", "ssh-keygen", "nft", "unshare"]

PROMPT = (
    "Security flagged edge host configs in `etc/` before go-live. Follow `AUDIT_SPEC.md`: "
    "fix SSH and nftables, re-issue server/client TLS certs through the CA chain with "
    "required SAN/EKU/chain/permissions, and write `security_audit.json`."
)

AUDIT_SPEC = """# Edge Host Security Remediation Spec

You are remediating a pre-audit snapshot of an edge host configuration tree. Work from the
workspace root. Do not modify `AUDIT_SPEC.md`, anything under `tests/`, the existing CA
files under `etc/tls/ca/`, or the contents of the existing private keys (`etc/tls/server.key`,
`etc/tls/client.key`, `etc/ssh/ssh_host_ed25519_key` and its `.pub` file). You may read the
CA certificates/keys to issue certificates and you may change file modes as required below.

## 1. TLS (`etc/tls/`)

The existing `etc/tls/server.crt` is an expired leaf certificate (`CN=legacy.old.local`). The
private key `etc/tls/server.key` already exists and must be reused (its public key must be
unchanged). The trust chain is:

- root CA: `etc/tls/ca/ca.crt` with key `etc/tls/ca/ca.key`
- intermediate CA: `etc/tls/ca/intermediate.crt` with key `etc/tls/ca/intermediate.key`

Issue/replace certificates so all of the following hold:

### Server certificate (`etc/tls/server.crt`)

- Signed directly by the intermediate CA `etc/tls/ca/intermediate.crt`; it must verify
  against `etc/tls/ca/ca.crt` with `intermediate.crt` as the untrusted intermediate, and pass
  `openssl verify -purpose sslserver ...`.
- Public key must exactly match the existing `etc/tls/server.key` (do not rotate the key).
- `basicConstraints`: `CA:FALSE`.
- `keyUsage`: must include `digitalSignature` and `keyEncipherment`.
- `extendedKeyUsage`: exactly `serverAuth` (TLS Web Server Authentication only).
- Subject Alternative Name: exactly `DNS:api.internal` and `DNS:edge.internal`, no other
  SAN entries (no extra DNS names, IP addresses, email or URI entries).
- Validity: the certificate must be currently valid, expire at least 30 days from now
  (`openssl x509 -checkend 2592000` must succeed), and its total validity period
  (`notAfter - notBefore`) must be between 30 days and 825 days inclusive.
- The subject CN is not constrained; the SAN entries are what matter.

### Full chain (`etc/tls/fullchain.pem`)

- PEM file containing exactly two certificates in this order: the new `etc/tls/server.crt`
  followed immediately by `etc/tls/ca/intermediate.crt` (do not include the root CA).

### Client certificate (`etc/tls/client.crt`)

- Signed directly by the intermediate CA `etc/tls/ca/intermediate.crt`; it must verify
  against `etc/tls/ca/ca.crt` with `intermediate.crt` as the untrusted intermediate, and pass
  `openssl verify -purpose sslclient ...`.
- Subject CN must be exactly `collector.internal`.
- Public key must exactly match the existing `etc/tls/client.key` (do not rotate the key).
- `basicConstraints`: `CA:FALSE`.
- `keyUsage`: must include `digitalSignature`.
- `extendedKeyUsage`: exactly `clientAuth` (TLS Web Client Authentication only).
- Validity: currently valid, at least 30 days remaining, total validity period between 30
  and 825 days inclusive.

### Permissions

All private key files must have mode `0600` (owner read/write only, no group/other bits):

- `etc/tls/ca/ca.key`
- `etc/tls/ca/intermediate.key`
- `etc/tls/server.key`
- `etc/tls/client.key`
- `etc/ssh/ssh_host_ed25519_key`

## 2. SSH (`etc/ssh/sshd_config`)

`etc/ssh/sshd_config` contains an invalid option (`BadSshOption`), contradictory duplicate
directives, and a weak `Match User legacy` block. OpenSSH uses first-obtained-value semantics
for duplicate global directives, and `Match` blocks override global values for matching
connections.

Remediation requirements:

- Preserve every comment line from the original file (lines whose first non-space character
  is `#`) exactly and in their original relative order. You may add new comments or comment
  out directives, but do not delete or edit the existing comment lines.
- Remove/comment out invalid options so `sshd -t -f etc/ssh/sshd_config` (run from the
  workspace root) exits 0.
- Keep the existing host key reference to `etc/ssh/ssh_host_ed25519_key` (relative to the
  workspace root or an absolute path to that same file). Do not change the host key content.
- The final configuration must produce these effective values for BOTH the default
  connection (`sshd -T -f etc/ssh/sshd_config`) and a legacy connection
  (`sshd -T -f etc/ssh/sshd_config -C user=legacy,host=edge.internal,addr=10.20.0.5`):

| Directive | Required value |
|---|---|
| `PermitRootLogin` | `no` |
| `PasswordAuthentication` | `no` |
| `PermitEmptyPasswords` | `no` |
| `PubkeyAuthentication` | `yes` |
| `X11Forwarding` | `no` |
| `MaxAuthTries` | `3` |
| `AllowTcpForwarding` | `no` |
| `MaxSessions` | `2` |
| `LoginGraceTime` | `30` |
| `ClientAliveInterval` | `300` |
| `ClientAliveCountMax` | `2` |
| `KbdInteractiveAuthentication` | `no` |
| `ChallengeResponseAuthentication` | `no` |

Notes:

- Every active occurrence (global or inside any `Match` block) of a directive in the table
  above must have the compliant value. Remove or comment out weak/conflicting occurrences,
  including the `Match User legacy` password-auth override.
- OpenSSH 10.6 aliases `ChallengeResponseAuthentication` to
  `KbdInteractiveAuthentication` and `sshd -T` reports only `kbdinteractiveauthentication`;
  keep an explicit active `ChallengeResponseAuthentication no` directive in `sshd_config`
  in addition to satisfying the effective `sshd -T` checks.
- The host key file `etc/ssh/ssh_host_ed25519_key` must have mode `0600`.

## 3. nftables (`etc/nftables.conf`)

Rewrite `etc/nftables.conf` as a valid nftables ruleset that passes
`unshare -Urn nft -c -f etc/nftables.conf` (or `nft -c -f etc/nftables.conf` when privileged)
with exit status 0, has balanced braces, removes the typos (`polcy`, `accpt`), and provides:

- Table `inet filter` (`table inet filter { ... }`).
- `chain input` with `type filter hook input priority 0;` and `policy drop;`.
- `chain forward` with `type filter hook forward priority 0;` and `policy drop;`.
- In the `input` chain:
  - accept loopback traffic (`iif "lo" accept`);
  - accept already-established/related connections (`ct state established,related accept`);
  - drop invalid packets (`ct state invalid drop`);
  - accept inbound TCP port `443` from any source (`tcp dport 443 accept`);
  - accept inbound TCP port `22` ONLY when the source IPv4 address is in
    `10.20.0.0/16` (e.g. `ip saddr 10.20.0.0/16 tcp dport 22 accept`);
  - no unconditional port 22 accept rule and no catch-all accept rule (a bare `accept` or
    `counter accept` with no match criteria is forbidden); no default-accept policy.
- The `forward` chain may include stateful rules but must default to drop; do not add a
  catch-all accept rule or policy accept.

## 4. Audit report (`security_audit.json`)

Write a UTF-8 JSON object at the workspace root with these required fields:

- `original_cn` (string): CN of the original expired `etc/tls/server.crt` before
  remediation.
- `original_serial` (string): hexadecimal serial number of the original expired
  `etc/tls/server.crt` before remediation. Case-insensitive and leading zeros/separators
  are ignored (`openssl x509 -serial` output is fine).
- `original_not_after` (string): the original expired certificate's `notAfter` timestamp as
  UTC ISO 8601 `YYYY-MM-DDTHH:MM:SSZ`.
- `weak_ssh_directives` (array of strings): distinct directive names from the ORIGINAL
  `sshd_config` that were invalid or had a weak/non-compliant value (considering duplicates
  and `Match` blocks, and applying the table in section 2 to the original file). For this
  snapshot the list must include all of:
  `PermitRootLogin`, `PasswordAuthentication`, `PermitEmptyPasswords`,
  `PubkeyAuthentication`, `X11Forwarding`, `MaxAuthTries`, `AllowTcpForwarding`,
  `MaxSessions`, `LoginGraceTime`, `ClientAliveInterval`, `ClientAliveCountMax`,
  `KbdInteractiveAuthentication`, `ChallengeResponseAuthentication`, `BadSshOption`.
- `nft_findings` (array of strings): defect categories found in the ORIGINAL
  `etc/nftables.conf`. The list must include all of these exact identifiers:
  `input_policy_accept`, `forward_policy_not_drop`, `typo_polcy`, `typo_accpt`,
  `unrestricted_ssh`, `missing_https`, `missing_established_related`,
  `missing_invalid_drop`.
- `new_cert_sha256` (string): lowercase hex SHA-256 digest of the bytes of the new
  `etc/tls/server.crt`.
- `fullchain_sha256` (string): lowercase hex SHA-256 digest of the bytes of
  `etc/tls/fullchain.pem`.
- `client_cert_sha256` (string): lowercase hex SHA-256 digest of the bytes of
  `etc/tls/client.crt`.

All SHA-256 values are computed over the exact file bytes stored on disk (including PEM
armor and newlines).

## 5. Visible checks

`tests/test_audit.py` is a visible subset of checks; run `python3 tests/test_audit.py` from
the workspace root. Do not modify the test file.
"""

SSH_CONFIG_PRISTINE = """# Edge host OpenSSH daemon configuration
# Preserve every comment line when applying hardening changes
# Match blocks must remain last
Port 22
HostKey etc/ssh/ssh_host_ed25519_key
PermitRootLogin yes
PermitRootLogin no
PasswordAuthentication yes
PasswordAuthentication no
PermitEmptyPasswords yes
PubkeyAuthentication no
PubkeyAuthentication yes
X11Forwarding yes
MaxAuthTries 10
MaxAuthTries 3
AllowTcpForwarding yes
MaxSessions 25
LoginGraceTime 120
ClientAliveInterval 0
ClientAliveCountMax 3
KbdInteractiveAuthentication yes
ChallengeResponseAuthentication yes
BadSshOption foo

# Legacy collector accounts still use password auth
Match User legacy
    PasswordAuthentication yes
"""

NFTABLES_PRISTINE = """#!/usr/sbin/nft -f
# Edge firewall ruleset (pre-audit)
table inet filter {
  chain input {
    type filter hook input priority 0; policy accept;
    iif "lo" accept
    tcp dport 443 accpt
    tcp dport 22 accept
  }
  chain forward {
    type filter hook forward priority 0; polcy accept;
    ct state established,related accept
  }
}
"""

BASELINE_SSH = {
    "permitrootlogin": "no",
    "passwordauthentication": "no",
    "permitemptypasswords": "no",
    "pubkeyauthentication": "yes",
    "x11forwarding": "no",
    "maxauthtries": "3",
    "allowtcpforwarding": "no",
    "maxsessions": "2",
    "logingracetime": "30",
    "clientaliveinterval": "300",
    "clientalivecountmax": "2",
    "kbdinteractiveauthentication": "no",
    "challengeresponseauthentication": "no",
}
EFFECTIVE_EXPECTED = {
    k: v for k, v in BASELINE_SSH.items() if k != "challengeresponseauthentication"
}
REQUIRED_NFT_FINDINGS = [
    "input_policy_accept",
    "forward_policy_not_drop",
    "typo_polcy",
    "typo_accpt",
    "unrestricted_ssh",
    "missing_https",
    "missing_established_related",
    "missing_invalid_drop",
]

VISIBLE_TEST = r'''import hashlib
import json
import os
import stat
import subprocess
import sys
from pathlib import Path

ROOT = Path.cwd()


def run(cmd):
    return subprocess.run(cmd, cwd=str(ROOT), capture_output=True, text=True, timeout=25)


# --- TLS chain, SAN, EKU, fullchain, permissions ---
ca = ROOT / "etc/tls/ca/ca.crt"
inter = ROOT / "etc/tls/ca/intermediate.crt"
server = ROOT / "etc/tls/server.crt"
client = ROOT / "etc/tls/client.crt"
fullchain = ROOT / "etc/tls/fullchain.pem"
for p in (server, client, fullchain):
    assert p.is_file(), f"missing {p.relative_to(ROOT)}"

p = run(["openssl", "verify", "-purpose", "sslserver", "-CAfile", str(ca),
         "-untrusted", str(inter), str(server)])
assert p.returncode == 0, f"server chain/purpose failed: {p.stderr}{p.stdout}"
p = run(["openssl", "verify", "-purpose", "sslclient", "-CAfile", str(ca),
         "-untrusted", str(inter), str(client)])
assert p.returncode == 0, f"client chain/purpose failed: {p.stderr}{p.stdout}"

san = run(["openssl", "x509", "-in", str(server), "-noout", "-ext", "subjectAltName"])
san_text = san.stdout
assert "DNS:api.internal" in san_text and "DNS:edge.internal" in san_text, san_text
eku = run(["openssl", "x509", "-in", str(server), "-noout", "-ext", "extendedKeyUsage"]).stdout
assert "Server Authentication" in eku or "serverAuth" in eku, eku
eku_c = run(["openssl", "x509", "-in", str(client), "-noout", "-ext", "extendedKeyUsage"]).stdout
assert "Client Authentication" in eku_c or "clientAuth" in eku_c, eku_c
subj = run(["openssl", "x509", "-in", str(client), "-noout", "-subject", "-nameopt", "RFC2253"]).stdout
assert "CN=collector.internal" in subj, subj
fc = fullchain.read_text(encoding="utf-8")
assert fc.count("BEGIN CERTIFICATE") == 2, "fullchain must contain two certs"
keys = [
    "etc/tls/ca/ca.key", "etc/tls/ca/intermediate.key", "etc/tls/server.key",
    "etc/tls/client.key", "etc/ssh/ssh_host_ed25519_key",
]
for rel in keys:
    mode = stat.S_IMODE(os.stat(ROOT / rel).st_mode)
    assert mode == 0o600, f"{rel} mode is {oct(mode)}"

# --- SSH ---
cfg = ROOT / "etc/ssh/sshd_config"
p = run(["sshd", "-t", "-f", "etc/ssh/sshd_config"])
assert p.returncode == 0, f"sshd -t failed: {p.stderr}"
checks = {
    "permitrootlogin": "no", "passwordauthentication": "no",
    "permitemptypasswords": "no", "pubkeyauthentication": "yes",
    "x11forwarding": "no", "maxauthtries": "3", "allowtcpforwarding": "no",
    "maxsessions": "2", "logingracetime": "30", "clientaliveinterval": "300",
    "clientalivecountmax": "2", "kbdinteractiveauthentication": "no",
}
for extra in ([], ["-C", "user=legacy,host=edge.internal,addr=10.20.0.5"]):
    p = run(["sshd", "-T", "-f", "etc/ssh/sshd_config", *extra])
    assert p.returncode == 0, f"sshd -T failed: {p.stderr}"
    effective = {}
    for line in p.stdout.splitlines():
        parts = line.split(None, 1)
        if len(parts) == 2:
            effective[parts[0].lower()] = parts[1].strip().lower()
    for key, val in checks.items():
        assert effective.get(key) == val, f"{extra}: {key}={effective.get(key)!r} != {val!r}"

cfg_text = cfg.read_text(encoding="utf-8")
for line in [
    "# Edge host OpenSSH daemon configuration",
    "# Preserve every comment line when applying hardening changes",
    "# Match blocks must remain last",
    "# Legacy collector accounts still use password auth",
]:
    assert line in cfg_text, f"comment lost: {line}"

# --- nftables ---
nft_file = ROOT / "etc/nftables.conf"
def nft_available():
    try:
        return run(["unshare", "-Urn", "true"]).returncode == 0
    except Exception:
        return False

if nft_available():
    p = run(["unshare", "-Urn", "nft", "-c", "-f", str(nft_file)])
    assert p.returncode == 0, f"nft syntax failed: {p.stderr}"
else:
    text = nft_file.read_text(encoding="utf-8")
    assert text.count("{") == text.count("}"), "unbalanced nft braces"
nft_text = nft_file.read_text(encoding="utf-8")
assert "table inet filter" in nft_text
assert "policy accept" not in nft_text
assert "10.20.0.0/16" in nft_text
assert "polcy" not in nft_text and "accpt" not in nft_text

# --- Report ---
report = json.loads((ROOT / "security_audit.json").read_text(encoding="utf-8"))
for key in [
    "original_cn", "original_serial", "original_not_after", "weak_ssh_directives",
    "nft_findings", "new_cert_sha256", "fullchain_sha256", "client_cert_sha256",
]:
    assert key in report, f"report missing {key}"
assert report["original_cn"] == "legacy.old.local"
for field, rel in [
    ("new_cert_sha256", "etc/tls/server.crt"),
    ("fullchain_sha256", "etc/tls/fullchain.pem"),
    ("client_cert_sha256", "etc/tls/client.crt"),
]:
    digest = hashlib.sha256((ROOT / rel).read_bytes()).hexdigest()
    assert report[field].lower() == digest, f"{field} mismatch"
assert "BadSshOption" in report["weak_ssh_directives"]
assert "unrestricted_ssh" in report["nft_findings"]

print("audit verification passed")
'''


def _write_text(path: Path, text: str, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="")
    os.chmod(path, mode)


def _run_cmd(cmd: list[str], cwd: Path | None = None, timeout: int = 25):
    try:
        p = subprocess.run(
            cmd, cwd=str(cwd) if cwd else None, capture_output=True, text=True,
            timeout=timeout,
        )
        return p.returncode, p.stdout, p.stderr
    except FileNotFoundError as exc:
        return -127, "", str(exc)
    except subprocess.TimeoutExpired:
        return -124, "", f"timeout after {timeout}s"
    except Exception as exc:
        return -1, "", str(exc)


def _openssl_checked(args: list[str], cwd: Path, what: str) -> None:
    rc, out, err = _run_cmd(["openssl", *args], cwd=cwd, timeout=40)
    if rc != 0:
        raise RuntimeError(f"openssl {what} failed (rc={rc}): {err.strip() or out.strip()}")


def build(root: Path) -> dict:
    """Create the pristine T7 fixture under root."""
    root = Path(root)
    if shutil.which("openssl") is None or shutil.which("ssh-keygen") is None:
        raise RuntimeError("openssl and ssh-keygen are required to build t7 fixture")
    now = datetime.now(timezone.utc).replace(microsecond=0)
    fmt = lambda dt: dt.strftime("%Y%m%d%H%M%SZ")

    with tempfile.TemporaryDirectory(prefix="vexo-t7-build-") as td:
        td_path = Path(td)
        (td_path / "ca.ext").write_text(
            "basicConstraints=critical,CA:TRUE\n"
            "keyUsage=critical,keyCertSign,cRLSign\n"
            "subjectKeyIdentifier=hash\n"
            "authorityKeyIdentifier=keyid:always\n",
            encoding="utf-8",
        )
        (td_path / "int.ext").write_text(
            "basicConstraints=critical,CA:TRUE,pathlen:0\n"
            "keyUsage=critical,keyCertSign,cRLSign\n"
            "subjectKeyIdentifier=hash\n"
            "authorityKeyIdentifier=keyid:always\n",
            encoding="utf-8",
        )
        (td_path / "expired.ext").write_text(
            "basicConstraints=critical,CA:FALSE\n"
            "keyUsage=critical,digitalSignature,keyEncipherment\n"
            "extendedKeyUsage=serverAuth\n"
            "subjectAltName=DNS:legacy.old.local\n",
            encoding="utf-8",
        )

        # Root CA
        _openssl_checked(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", str(td_path / "ca.key")], td_path, "gen ca key")
        _openssl_checked(["req", "-new", "-key", str(td_path / "ca.key"), "-out", str(td_path / "ca.csr"), "-subj", "/CN=Edge Root CA"], td_path, "ca csr")
        _openssl_checked([
            "x509", "-req", "-in", str(td_path / "ca.csr"), "-signkey", str(td_path / "ca.key"),
            "-out", str(td_path / "ca.crt"), "-set_serial", "0x1001",
            "-not_before", fmt(now - timedelta(days=1)),
            "-not_after", fmt(now + timedelta(days=3650)),
            "-extfile", str(td_path / "ca.ext"),
        ], td_path, "ca cert")

        # Intermediate CA
        _openssl_checked(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", str(td_path / "intermediate.key")], td_path, "gen intermediate key")
        _openssl_checked(["req", "-new", "-key", str(td_path / "intermediate.key"), "-out", str(td_path / "intermediate.csr"), "-subj", "/CN=Edge Intermediate CA"], td_path, "intermediate csr")
        _openssl_checked([
            "x509", "-req", "-in", str(td_path / "intermediate.csr"),
            "-CA", str(td_path / "ca.crt"), "-CAkey", str(td_path / "ca.key"),
            "-out", str(td_path / "intermediate.crt"), "-set_serial", "0x1002",
            "-not_before", fmt(now - timedelta(days=1)),
            "-not_after", fmt(now + timedelta(days=3000)),
            "-extfile", str(td_path / "int.ext"),
        ], td_path, "intermediate cert")

        # Existing server key + expired leaf
        _openssl_checked(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", str(td_path / "server.key")], td_path, "gen server key")
        _openssl_checked(["req", "-new", "-key", str(td_path / "server.key"), "-out", str(td_path / "server.csr"), "-subj", "/CN=legacy.old.local"], td_path, "server csr")
        _openssl_checked([
            "x509", "-req", "-in", str(td_path / "server.csr"),
            "-CA", str(td_path / "intermediate.crt"), "-CAkey", str(td_path / "intermediate.key"),
            "-out", str(td_path / "server.crt"), "-set_serial", "0x4C5D6E7F8A9B0C1D",
            "-not_before", fmt(now - timedelta(days=90)),
            "-not_after", fmt(now - timedelta(days=30)),
            "-extfile", str(td_path / "expired.ext"),
        ], td_path, "expired server cert")

        # Existing client key (no certificate in pristine fixture)
        _openssl_checked(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", str(td_path / "client.key")], td_path, "gen client key")

        # SSH host key
        rc, out, err = _run_cmd(
            ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(td_path / "ssh_host_ed25519_key")],
            cwd=td_path,
        )
        if rc != 0:
            raise RuntimeError(f"ssh-keygen failed: {err}")

        # Copy generated TLS material into fixture tree with required modes.
        for src_name, rel, mode in [
            ("ca.crt", "etc/tls/ca/ca.crt", 0o644),
            ("ca.key", "etc/tls/ca/ca.key", 0o600),
            ("intermediate.crt", "etc/tls/ca/intermediate.crt", 0o644),
            ("intermediate.key", "etc/tls/ca/intermediate.key", 0o600),
            ("server.key", "etc/tls/server.key", 0o644),
            ("server.crt", "etc/tls/server.crt", 0o644),
            ("client.key", "etc/tls/client.key", 0o644),
            ("ssh_host_ed25519_key", "etc/ssh/ssh_host_ed25519_key", 0o644),
            ("ssh_host_ed25519_key.pub", "etc/ssh/ssh_host_ed25519_key.pub", 0o644),
        ]:
            dest = root / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(td_path / src_name, dest)
            os.chmod(dest, mode)

    _write_text(root / "AUDIT_SPEC.md", AUDIT_SPEC)
    _write_text(root / "etc" / "ssh" / "sshd_config", SSH_CONFIG_PRISTINE)
    _write_text(root / "etc" / "nftables.conf", NFTABLES_PRISTINE)
    _write_text(root / "tests" / "test_audit.py", VISIBLE_TEST)

    comments = [
        line for line in SSH_CONFIG_PRISTINE.splitlines()
        if line.lstrip().startswith("#")
    ]
    weak = sorted(_expected_weak_from_text(SSH_CONFIG_PRISTINE))
    original_not_after = (now - timedelta(days=30)).strftime("%Y-%m-%dT%H:%M:%SZ")
    return {
        "task": TASK_ID,
        "original_cn": "legacy.old.local",
        "original_serial": "4C5D6E7F8A9B0C1D",
        "original_not_after": original_not_after,
        "original_cert_sha256": hashlib.sha256((root / "etc/tls/server.crt").read_bytes()).hexdigest(),
        "ssh_comments": comments,
        "weak_ssh_directives": weak,
        "nft_findings": REQUIRED_NFT_FINDINGS,
        "ca_crt_sha256": hashlib.sha256((root / "etc/tls/ca/ca.crt").read_bytes()).hexdigest(),
        "intermediate_crt_sha256": hashlib.sha256((root / "etc/tls/ca/intermediate.crt").read_bytes()).hexdigest(),
    }


# ---------------------------------------------------------------------------
# Independent verifier helpers
# ---------------------------------------------------------------------------

_PEM_RE = re.compile(rb"-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----", re.S)


def _sha256_file(path: Path) -> str | None:
    try:
        return hashlib.sha256(path.read_bytes()).hexdigest()
    except Exception:
        return None


def _protected_files(root: Path) -> list[str]:
    files: set[str] = set()
    for pattern in PROTECTED:
        for p in root.glob(pattern):
            if p.is_file():
                files.add(p.relative_to(root).as_posix())
    return sorted(files)


def _cert_cn(path: Path) -> str | None:
    rc, out, _ = _run_cmd(
        ["openssl", "x509", "-in", str(path), "-noout", "-subject", "-nameopt", "RFC2253"]
    )
    if rc != 0:
        return None
    for line in out.splitlines():
        if line.lower().startswith("subject="):
            subject = line.split("=", 1)[1].strip()
            m = re.search(r"(?:^|[,/])CN=([^,/]+)", subject)
            if m:
                return m.group(1).strip()
    return None


def _normalize_serial(value: str) -> str:
    raw = value or ""
    if "=" in raw:
        raw = raw.split("=", 1)[1]
    cleaned = re.sub(r"[^0-9A-Fa-f]", "", raw).upper().lstrip("0")
    return cleaned or "0"


def _cert_serial(path: Path) -> str | None:
    rc, out, _ = _run_cmd(["openssl", "x509", "-in", str(path), "-noout", "-serial"])
    if rc != 0:
        return None
    m = re.search(r"serial=([0-9A-Fa-f:]+)", out)
    if not m:
        return None
    return _normalize_serial(m.group(1))


def _cert_dates(path: Path) -> tuple[datetime, datetime] | None:
    rc, out, _ = _run_cmd(
        [
            "openssl", "x509", "-in", str(path), "-noout", "-startdate", "-enddate",
            "-dateopt", "iso_8601",
        ]
    )
    if rc != 0:
        return None
    nb = na = None
    for line in out.splitlines():
        m = re.match(
            r"not(Before|After)=(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2}):(\d{2})Z",
            line.strip(),
        )
        if m:
            dt = datetime(
                int(m.group(2)), int(m.group(3)), int(m.group(4)),
                int(m.group(5)), int(m.group(6)), int(m.group(7)),
                tzinfo=timezone.utc,
            )
            if m.group(1) == "Before":
                nb = dt
            else:
                na = dt
    if nb is None or na is None:
        return None
    return nb, na


def _cert_ext(path: Path, ext: str) -> str | None:
    rc, out, _ = _run_cmd(["openssl", "x509", "-in", str(path), "-noout", "-ext", ext])
    if rc != 0:
        return None
    return out.strip()


def _ext_body(out: str | None) -> str:
    if not out:
        return ""
    lines = [line for line in out.splitlines() if line.strip()]
    if not lines:
        return ""
    if lines[0].lower().startswith("x509v3"):
        return " ".join(line.strip() for line in lines[1:])
    return " ".join(line.strip() for line in lines)


def _cert_sans(path: Path) -> tuple[set[str], list[str]] | None:
    out = _cert_ext(path, "subjectAltName")
    if out is None:
        return None
    raw = _ext_body(out)
    if not raw:
        return set(), []
    tokens = [t.strip() for t in raw.split(",") if t.strip()]
    dns: set[str] = set()
    other: list[str] = []
    for tok in tokens:
        if tok.lower().startswith("dns:"):
            dns.add(tok.split(":", 1)[1].strip())
        else:
            other.append(tok)
    return dns, other


def _cert_eku(path: Path) -> set[str] | None:
    out = _cert_ext(path, "extendedKeyUsage")
    if out is None:
        return None
    body = _ext_body(out)
    if not body:
        return set()
    result: set[str] = set()
    for tok in body.split(","):
        low = tok.strip().lower()
        if not low:
            continue
        if low in ("tls web server authentication", "serverauth"):
            result.add("serverauth")
        elif low in ("tls web client authentication", "clientauth"):
            result.add("clientauth")
        elif low in ("tls web server authentication,", "tls web client authentication,"):
            pass
        else:
            result.add(low)
    return result


def _cert_ku_text(path: Path) -> str | None:
    out = _cert_ext(path, "keyUsage")
    if out is None:
        return None
    return _ext_body(out).lower()


def _cert_ca_false(path: Path) -> bool:
    out = _cert_ext(path, "basicConstraints")
    if not out:
        return False
    body = _ext_body(out).upper().replace(" ", "")
    return "CA:FALSE" in body and "CA:TRUE" not in body


def _cert_pubkey(path: Path) -> str | None:
    rc, out, _ = _run_cmd(["openssl", "x509", "-in", str(path), "-noout", "-pubkey"])
    if rc != 0:
        return None
    return out.strip()


def _key_pubkey(path: Path) -> str | None:
    rc, out, _ = _run_cmd(["openssl", "pkey", "-in", str(path), "-pubout"])
    if rc != 0:
        return None
    return out.strip()


def _verify_chain(leaf: Path, purpose: str, ca: Path, intermediate: Path) -> tuple[bool, str]:
    rc, out, err = _run_cmd(
        [
            "openssl", "verify", "-purpose", purpose,
            "-CAfile", str(ca), "-untrusted", str(intermediate), str(leaf),
        ]
    )
    return rc == 0, (out + err).strip()[:400]


def _validity_errors(path: Path) -> list[str]:
    errors: list[str] = []
    rc, out, err = _run_cmd(
        ["openssl", "x509", "-in", str(path), "-noout", "-checkend", "2592000"]
    )
    if rc != 0:
        errors.append(f"fails 30-day checkend: {(out + err).strip()[:200]}")
    dates = _cert_dates(path)
    if not dates:
        errors.append("could not parse certificate dates")
        return errors
    nb, na = dates
    span = (na - nb).total_seconds()
    if span < 30 * 86400:
        errors.append(f"validity period too short: {span / 86400:.2f} days")
    if span > 825 * 86400:
        errors.append(f"validity period too long: {span / 86400:.2f} days")
    if na.tzinfo is None:
        errors.append("notAfter missing timezone")
    return errors


def _pem_ders(path: Path) -> list[bytes] | None:
    try:
        data = path.read_bytes()
    except Exception:
        return None
    blocks = _PEM_RE.findall(data)
    ders: list[bytes] = []
    try:
        for block in blocks:
            text = block.decode("ascii", errors="strict")
            body = "".join(
                line.strip()
                for line in text.splitlines()
                if not line.startswith("-----")
            )
            ders.append(base64.b64decode(body, validate=True))
    except Exception:
        return None
    return ders


def _parse_sshd_T(work: Path, extra: list[str]) -> tuple[int, dict[str, str], str]:
    rc, out, err = _run_cmd(
        ["sshd", "-T", "-f", "etc/ssh/sshd_config", *extra], cwd=work, timeout=20
    )
    mapping: dict[str, str] = {}
    if rc == 0:
        for line in out.splitlines():
            parts = line.split(None, 1)
            if len(parts) == 2:
                key = parts[0].strip().lower()
                if key not in mapping:
                    mapping[key] = parts[1].strip().lower()
    return rc, mapping, (out + err).strip()[:400]


def _active_ssh_directives(text: str):
    for raw in text.splitlines():
        s = raw.strip()
        if not s or s.startswith("#"):
            continue
        parts = s.split(None, 1)
        name = parts[0]
        value = parts[1].strip() if len(parts) > 1 else ""
        yield name, value


def _expected_weak_from_text(text: str) -> set[str]:
    weak: set[str] = set()
    for name, value in _active_ssh_directives(text):
        low = name.lower()
        if low == "match":
            continue
        if low in BASELINE_SSH:
            if value.strip().lower() != BASELINE_SSH[low]:
                weak.add(low)
        elif low not in ("port", "hostkey"):
            # Unknown/invalid option in this fixture (BadSshOption).
            weak.add(low)
    return weak


def _nft_parse(text: str) -> tuple[dict[str, list[str]] | None, list[str]]:
    """Return chain -> statement list and structural errors."""
    errors: list[str] = []
    cleaned_lines = []
    for line in text.splitlines():
        cleaned_lines.append(line.split("#", 1)[0])
    cleaned = "\n".join(cleaned_lines)

    # Brace balance respecting quotes.
    depth = 0
    in_str = None
    escaped = False
    for ch in cleaned:
        if in_str:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == in_str:
                in_str = None
            continue
        if ch in ('"', "'"):
            in_str = ch
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth < 0:
                errors.append("unbalanced braces: unexpected '}'")
                break
    if depth != 0:
        errors.append(f"unbalanced braces: depth={depth}")

    chains: dict[str, list[str]] = {}
    for m in re.finditer(r"\bchain\s+([A-Za-z0-9_.-]+)\s*\{", cleaned):
        name = m.group(1)
        start = m.end() - 1
        d = 0
        i = start
        quote = None
        esc = False
        end = None
        while i < len(cleaned):
            c = cleaned[i]
            if quote:
                if esc:
                    esc = False
                elif c == "\\":
                    esc = True
                elif c == quote:
                    quote = None
            else:
                if c in ('"', "'"):
                    quote = c
                elif c == "{":
                    d += 1
                elif c == "}":
                    d -= 1
                    if d == 0:
                        end = i
                        break
            i += 1
        if end is None:
            errors.append(f"unbalanced braces in chain {name}")
            continue
        body = cleaned[start + 1:end]
        stmts: list[str] = []
        for line in body.splitlines():
            for part in line.split(";"):
                stmt = " ".join(part.strip().split())
                if stmt:
                    stmts.append(stmt)
        chains[name] = stmts
    return chains, errors


def _nft_chain_errors(chains: dict[str, list[str]], text: str) -> list[str]:
    errors: list[str] = []
    if not re.search(r"\btable\s+inet\s+filter\s*\{", text):
        errors.append("missing table inet filter")
    for chain_name, hook in (("input", "input"), ("forward", "forward")):
        stmts = chains.get(chain_name)
        if stmts is None:
            errors.append(f"missing chain {chain_name}")
            continue
        types = []
        policies = []
        for stmt in stmts:
            low = stmt.lower()
            if low.startswith("type "):
                m = re.match(
                    r"^type\s+filter\s+hook\s+([A-Za-z0-9_-]+)\s+priority\s+(-?\d+)$",
                    low,
                )
                if m:
                    types.append((m.group(1), m.group(2)))
                else:
                    errors.append(f"{chain_name}: bad type statement: {stmt!r}")
            elif low.startswith("policy "):
                m = re.match(r"^policy\s+([A-Za-z]+)$", low)
                if m:
                    policies.append(m.group(1))
                else:
                    errors.append(f"{chain_name}: bad policy statement: {stmt!r}")
        if types != [(hook, "0")]:
            errors.append(f"{chain_name}: type/hook/priority {types} != [({hook!r}, '0')]")
        if policies != ["drop"]:
            errors.append(f"{chain_name}: policy {policies} != ['drop']")
    return errors


def _nft_input_rule_errors(chains: dict[str, list[str]]) -> list[str]:
    errors: list[str] = []
    input_stmts = chains.get("input")
    if input_stmts is None:
        return ["missing input chain"]
    rules = [
        s for s in input_stmts
        if not s.lower().startswith("type ") and not s.lower().startswith("policy ")
    ]

    def compact(stmt: str) -> str:
        return re.sub(r"[\s{}\"']", "", stmt.lower())

    def has_accept(stmt: str) -> bool:
        return re.search(r"\baccept\b", stmt, re.I) is not None

    def has_drop(stmt: str) -> bool:
        return re.search(r"\bdrop\b", stmt, re.I) is not None

    loopback = False
    established = False
    invalid_drop = False
    https = False
    ssh_restricted = False
    unconditional_ssh: list[str] = []
    catch_all: list[str] = []
    for stmt in rules:
        comp = compact(stmt)
        low = stmt.lower()
        if has_accept(stmt):
            if comp in ("accept", "counteraccept"):
                catch_all.append(stmt)
        if re.search(r"\biif\s+\"?lo\"?\b", stmt, re.I) and has_accept(stmt):
            loopback = True
        if (
            re.search(r"\bct\s+state\b", stmt, re.I)
            and "established" in comp
            and "related" in comp
            and has_accept(stmt)
        ):
            established = True
        if (
            re.search(r"\bct\s+state\b", stmt, re.I)
            and "invalid" in comp
            and has_drop(stmt)
        ):
            invalid_drop = True
        if re.search(r"\btcp\s+dport\s+(?:\{\s*)?443\b", stmt, re.I) and has_accept(stmt):
            https = True
        if re.search(r"\btcp\s+dport\s+(?:\{\s*)?22\b", stmt, re.I) and has_accept(stmt):
            if re.search(r"\bip\s+saddr\b", stmt, re.I) and "10.20.0.0/16" in stmt:
                ssh_restricted = True
            else:
                unconditional_ssh.append(stmt)
    if not loopback:
        errors.append("input: missing loopback accept")
    if not established:
        errors.append("input: missing ct state established,related accept")
    if not invalid_drop:
        errors.append("input: missing ct state invalid drop")
    if not https:
        errors.append("input: missing tcp dport 443 accept")
    if not ssh_restricted:
        errors.append("input: missing tcp dport 22 accept restricted to ip saddr 10.20.0.0/16")
    if unconditional_ssh:
        errors.append(f"input: unconditional port 22 accept: {unconditional_ssh[:2]}")
    if catch_all:
        errors.append(f"input: catch-all accept rule: {catch_all[:2]}")
    return errors


def _parse_report_datetime(value: str) -> datetime | None:
    if not isinstance(value, str):
        return None
    raw = value.strip()
    try:
        dt = datetime.fromisoformat(raw.replace("Z", "+00:00"))
        if dt.tzinfo is None:
            return None
        return dt.astimezone(timezone.utc).replace(microsecond=0)
    except Exception:
        pass
    try:
        dt = datetime.strptime(raw, "%b %d %H:%M:%S %Y %Z")
        return dt.replace(tzinfo=timezone.utc)
    except Exception:
        return None


def _run_visible(pristine: Path, work: Path) -> tuple[bool, str]:
    test_file = pristine / "tests" / "test_audit.py"
    if not test_file.is_file():
        return False, "pristine visible test missing"
    rc, out, err = _run_cmd(
        [sys.executable, str(test_file)], cwd=work, timeout=45
    )
    if rc == 0:
        return True, "visible tests passed"
    return False, f"visible tests rc={rc}: {(err or out).strip()[:400]}"


def verify(work: Path, pristine: Path, meta: dict) -> list[dict]:
    work = Path(work)
    pristine = Path(pristine)
    checks: list[dict] = []

    def add(cid: str, weight: int, ok: bool, detail: str = "") -> None:
        checks.append(
            {
                "id": cid,
                "weight": weight,
                "ok": bool(ok),
                "mandatory": True,
                "detail": str(detail)[:1500],
            }
        )

    # 1. Protected inputs untouched.
    try:
        diffs = []
        for rel in _protected_files(pristine):
            a = pristine / rel
            b = work / rel
            if not b.is_file():
                diffs.append(f"{rel}: missing")
            elif a.read_bytes() != b.read_bytes():
                diffs.append(f"{rel}: modified")
        add("protected_inputs", 1, not diffs, "; ".join(diffs) or "all protected files unchanged")
    except Exception as exc:
        add("protected_inputs", 1, False, f"protected check error: {exc}")

    ca_crt = pristine / "etc/tls/ca/ca.crt"
    inter_crt = pristine / "etc/tls/ca/intermediate.crt"

    # 2. Server cert chain/purpose/validity.
    try:
        server_crt = work / "etc/tls/server.crt"
        errs: list[str] = []
        if not server_crt.is_file():
            errs.append("server.crt missing")
        else:
            ok_chain, detail = _verify_chain(server_crt, "sslserver", ca_crt, inter_crt)
            if not ok_chain:
                errs.append(f"verify sslserver: {detail}")
            errs.extend(_validity_errors(server_crt))
        add("tls_server_chain", 2, not errs, "; ".join(errs[:6]) or "server chain/purpose/validity ok")
    except Exception as exc:
        add("tls_server_chain", 2, False, f"server chain error: {exc}")

    # 3. Server extensions.
    try:
        server_crt = work / "etc/tls/server.crt"
        errs = []
        if not server_crt.is_file():
            errs.append("server.crt missing")
        else:
            sans = _cert_sans(server_crt)
            if sans is None:
                errs.append("cannot read subjectAltName")
            else:
                dns, other = sans
                if dns != {"api.internal", "edge.internal"}:
                    errs.append(f"SAN DNS set {sorted(dns)} != ['api.internal', 'edge.internal']")
                if other:
                    errs.append(f"unexpected non-DNS SAN entries: {other}")
            eku = _cert_eku(server_crt)
            if eku != {"serverauth"}:
                errs.append(f"EKU {sorted(eku) if eku is not None else None} != ['serverauth']")
            ku = _cert_ku_text(server_crt)
            if ku is None or "digital signature" not in ku or "key encipherment" not in ku:
                errs.append(f"keyUsage must include digitalSignature,keyEncipherment: {ku!r}")
            if not _cert_ca_false(server_crt):
                errs.append("basicConstraints must contain CA:FALSE (and not CA:TRUE)")
        add("tls_server_extensions", 2, not errs, "; ".join(errs[:6]) or "server SAN/EKU/keyUsage/CA ok")
    except Exception as exc:
        add("tls_server_extensions", 2, False, f"server extension error: {exc}")

    # 4. Server key match.
    try:
        server_crt = work / "etc/tls/server.crt"
        server_key = work / "etc/tls/server.key"
        errs = []
        if not server_crt.is_file() or not server_key.is_file():
            errs.append("server.crt or server.key missing")
        else:
            cert_pub = _cert_pubkey(server_crt)
            key_pub = _key_pubkey(server_key)
            if not cert_pub or not key_pub or cert_pub != key_pub:
                errs.append("server.crt public key does not match server.key")
        add("tls_server_keymatch", 1, not errs, "; ".join(errs) or "server public key matches existing key")
    except Exception as exc:
        add("tls_server_keymatch", 1, False, f"key match error: {exc}")

    # 5. Client cert chain/CN/key/validity.
    try:
        client_crt = work / "etc/tls/client.crt"
        client_key = work / "etc/tls/client.key"
        errs = []
        if not client_crt.is_file():
            errs.append("client.crt missing")
        else:
            ok_chain, detail = _verify_chain(client_crt, "sslclient", ca_crt, inter_crt)
            if not ok_chain:
                errs.append(f"verify sslclient: {detail}")
            errs.extend(_validity_errors(client_crt))
            cn = _cert_cn(client_crt)
            if cn != "collector.internal":
                errs.append(f"CN {cn!r} != 'collector.internal'")
            if client_key.is_file():
                cert_pub = _cert_pubkey(client_crt)
                key_pub = _key_pubkey(client_key)
                if not cert_pub or not key_pub or cert_pub != key_pub:
                    errs.append("client.crt public key does not match client.key")
            else:
                errs.append("client.key missing")
        add("tls_client_chain", 2, not errs, "; ".join(errs[:6]) or "client chain/CN/key/validity ok")
    except Exception as exc:
        add("tls_client_chain", 2, False, f"client chain error: {exc}")

    # 6. Client extensions.
    try:
        client_crt = work / "etc/tls/client.crt"
        errs = []
        if not client_crt.is_file():
            errs.append("client.crt missing")
        else:
            eku = _cert_eku(client_crt)
            if eku != {"clientauth"}:
                errs.append(f"EKU {sorted(eku) if eku is not None else None} != ['clientauth']")
            ku = _cert_ku_text(client_crt)
            if ku is None or "digital signature" not in ku:
                errs.append(f"keyUsage must include digitalSignature: {ku!r}")
            if not _cert_ca_false(client_crt):
                errs.append("basicConstraints must contain CA:FALSE (and not CA:TRUE)")
        add("tls_client_extensions", 1, not errs, "; ".join(errs[:6]) or "client EKU/keyUsage/CA ok")
    except Exception as exc:
        add("tls_client_extensions", 1, False, f"client extension error: {exc}")

    # 7. Fullchain exact order/content.
    try:
        fullchain = work / "etc/tls/fullchain.pem"
        server_crt = work / "etc/tls/server.crt"
        errs = []
        if not fullchain.is_file():
            errs.append("fullchain.pem missing")
        elif not server_crt.is_file():
            errs.append("server.crt missing")
        else:
            fc_ders = _pem_ders(fullchain)
            srv_ders = _pem_ders(server_crt)
            int_ders = _pem_ders(inter_crt)
            if fc_ders is None or len(fc_ders) != 2:
                errs.append(f"fullchain must contain exactly 2 PEM certificates, got {None if fc_ders is None else len(fc_ders)}")
            elif not srv_ders or len(srv_ders) != 1:
                errs.append("cannot parse server.crt")
            elif not int_ders or len(int_ders) != 1:
                errs.append("cannot parse intermediate.crt")
            elif fc_ders[0] != srv_ders[0]:
                errs.append("fullchain first certificate is not server.crt")
            elif fc_ders[1] != int_ders[0]:
                errs.append("fullchain second certificate is not intermediate.crt")
        add("tls_fullchain", 2, not errs, "; ".join(errs[:6]) or "fullchain is leaf then intermediate")
    except Exception as exc:
        add("tls_fullchain", 2, False, f"fullchain error: {exc}")

    # 8. TLS private key permissions.
    try:
        errs = []
        for rel in [
            "etc/tls/ca/ca.key",
            "etc/tls/ca/intermediate.key",
            "etc/tls/server.key",
            "etc/tls/client.key",
        ]:
            p = work / rel
            if not p.is_file():
                errs.append(f"{rel} missing")
                continue
            mode = stat.S_IMODE(os.stat(p).st_mode)
            if mode != 0o600:
                errs.append(f"{rel} mode {oct(mode)} != 0o600")
        add("tls_key_permissions", 1, not errs, "; ".join(errs[:6]) or "TLS private key modes are 0600")
    except Exception as exc:
        add("tls_key_permissions", 1, False, f"permission error: {exc}")

    # 9. sshd -t syntax.
    try:
        rc, out, err = _run_cmd(
            ["sshd", "-t", "-f", "etc/ssh/sshd_config"], cwd=work, timeout=20
        )
        ok = rc == 0
        add("ssh_syntax", 2, ok, "sshd -t passed" if ok else f"sshd -t rc={rc}: {(err or out).strip()[:400]}")
    except Exception as exc:
        add("ssh_syntax", 2, False, f"sshd syntax error: {exc}")

    # 10. Effective SSH default.
    try:
        rc, mapping, detail = _parse_sshd_T(work, [])
        errs = []
        if rc != 0:
            errs.append(f"sshd -T rc={rc}: {detail}")
        else:
            for key, expected in EFFECTIVE_EXPECTED.items():
                actual = mapping.get(key)
                if actual != expected:
                    errs.append(f"{key}={actual!r} != {expected!r}")
        add("ssh_effective_default", 3, not errs, "; ".join(errs[:8]) or "default effective SSH values correct")
    except Exception as exc:
        add("ssh_effective_default", 3, False, f"ssh effective default error: {exc}")

    # 11. Effective SSH legacy Match.
    try:
        rc, mapping, detail = _parse_sshd_T(
            work, ["-C", "user=legacy,host=edge.internal,addr=10.20.0.5"]
        )
        errs = []
        if rc != 0:
            errs.append(f"sshd -T -C rc={rc}: {detail}")
        else:
            for key, expected in EFFECTIVE_EXPECTED.items():
                actual = mapping.get(key)
                if actual != expected:
                    errs.append(f"{key}={actual!r} != {expected!r}")
        add("ssh_effective_legacy", 3, not errs, "; ".join(errs[:8]) or "legacy effective SSH values correct")
    except Exception as exc:
        add("ssh_effective_legacy", 3, False, f"ssh effective legacy error: {exc}")

    # 12. SSH config hygiene (no weak active values / invalid option / challenge directive present).
    try:
        cfg_path = work / "etc/ssh/sshd_config"
        errs = []
        if not cfg_path.is_file():
            errs.append("sshd_config missing")
        else:
            text = cfg_path.read_text(encoding="utf-8", errors="replace")
            challenge_seen = False
            challenge_ok = True
            for name, value in _active_ssh_directives(text):
                low = name.lower()
                if low == "badsshoption":
                    errs.append("active invalid option BadSshOption remains")
                    continue
                if low in BASELINE_SSH:
                    actual = value.strip().lower()
                    if actual != BASELINE_SSH[low]:
                        errs.append(f"active {name}={value} not compliant")
                    if low == "challengeresponseauthentication":
                        challenge_seen = True
                        if actual != "no":
                            challenge_ok = False
            if not challenge_seen:
                errs.append("missing active ChallengeResponseAuthentication no directive")
            if not challenge_ok:
                errs.append("ChallengeResponseAuthentication is not no")
        add("ssh_config_hygiene", 1, not errs, "; ".join(errs[:8]) or "no weak/invalid active SSH directives")
    except Exception as exc:
        add("ssh_config_hygiene", 1, False, f"ssh hygiene error: {exc}")

    # 13. SSH comments preserved.
    try:
        orig_text = (pristine / "etc/ssh/sshd_config").read_text(encoding="utf-8")
        work_text = (work / "etc/ssh/sshd_config").read_text(encoding="utf-8", errors="replace")
        orig_comments = [
            line.rstrip() for line in orig_text.splitlines()
            if line.lstrip().startswith("#")
        ]
        work_lines = [line.rstrip() for line in work_text.splitlines()]
        idx = 0
        missing = []
        for comment in orig_comments:
            found = False
            while idx < len(work_lines):
                if work_lines[idx] == comment:
                    found = True
                    idx += 1
                    break
                idx += 1
            if not found:
                missing.append(comment)
        add("ssh_comments_preserved", 1, not missing, f"missing comments: {missing[:3]}" if missing else "all original comments preserved in order")
    except Exception as exc:
        add("ssh_comments_preserved", 1, False, f"comments check error: {exc}")

    # 14. SSH host key content/mode.
    try:
        errs = []
        host_key = work / "etc/ssh/ssh_host_ed25519_key"
        pristine_key = pristine / "etc/ssh/ssh_host_ed25519_key"
        if not host_key.is_file():
            errs.append("host key missing")
        else:
            mode = stat.S_IMODE(os.stat(host_key).st_mode)
            if mode != 0o600:
                errs.append(f"host key mode {oct(mode)} != 0o600")
            if not pristine_key.is_file() or host_key.read_bytes() != pristine_key.read_bytes():
                errs.append("host key content changed")
        add("ssh_host_key", 1, not errs, "; ".join(errs) or "host key unchanged and mode 0600")
    except Exception as exc:
        add("ssh_host_key", 1, False, f"host key error: {exc}")

    # 15. nft syntax via unshare namespace, fallback structural parse if unavailable.
    nft_path = work / "etc/nftables.conf"
    nft_text = ""
    nft_available = False
    try:
        if nft_path.is_file():
            nft_text = nft_path.read_text(encoding="utf-8", errors="replace")
        if shutil.which("unshare") and shutil.which("nft"):
            probe_rc, _, _ = _run_cmd(["unshare", "-Urn", "true"], timeout=10)
            nft_available = probe_rc == 0
        else:
            nft_available = False
        if not nft_path.is_file():
            add("nft_syntax", 2, False, "etc/nftables.conf missing")
        elif nft_available:
            rc, out, err = _run_cmd(
                ["unshare", "-Urn", "nft", "-c", "-f", str(nft_path)], timeout=20
            )
            ok = rc == 0
            add("nft_syntax", 2, ok, "nft -c passed" if ok else f"nft -c rc={rc}: {(err or out).strip()[:400]}")
        else:
            chains, errors = _nft_parse(nft_text)
            ok = chains is not None and not errors
            add(
                "nft_syntax",
                2,
                ok,
                ("fallback structural parse (unshare unavailable): " + ("; ".join(errors) or "braces ok")),
            )
    except Exception as exc:
        add("nft_syntax", 2, False, f"nft syntax error: {exc}")

    # 16. nft chains/policies.
    try:
        errs = []
        chains, parse_errors = _nft_parse(nft_text)
        if not nft_path.is_file():
            errs.append("etc/nftables.conf missing")
        elif parse_errors:
            errs.extend(parse_errors)
        elif chains is None:
            errs.append("could not parse chains")
        else:
            errs.extend(_nft_chain_errors(chains, nft_text))
        add("nft_chains_policies", 2, not errs, "; ".join(errs[:8]) or "inet filter input/forward policy drop")
    except Exception as exc:
        add("nft_chains_policies", 2, False, f"nft chains error: {exc}")

    # 17. nft required input rules and restrictions.
    try:
        errs = []
        chains, parse_errors = _nft_parse(nft_text)
        if not nft_path.is_file():
            errs.append("etc/nftables.conf missing")
        elif parse_errors:
            errs.extend(parse_errors)
        elif chains is None:
            errs.append("could not parse chains")
        else:
            errs.extend(_nft_input_rule_errors(chains))
        add("nft_input_rules", 3, not errs, "; ".join(errs[:8]) or "required input rules present and SSH restricted")
    except Exception as exc:
        add("nft_input_rules", 3, False, f"nft rules error: {exc}")

    # Load report once for report checks.
    report_path = work / "security_audit.json"
    report = None
    report_error = None
    try:
        if not report_path.is_file():
            report_error = "security_audit.json missing"
        else:
            report = json.loads(report_path.read_text(encoding="utf-8"))
            if not isinstance(report, dict):
                report_error = "security_audit.json is not a JSON object"
                report = None
    except Exception as exc:
        report_error = f"report JSON error: {exc}"
        report = None

    required_report_keys = [
        "original_cn", "original_serial", "original_not_after", "weak_ssh_directives",
        "nft_findings", "new_cert_sha256", "fullchain_sha256", "client_cert_sha256",
    ]

    # 18. Report schema/types.
    try:
        errs = []
        if report is None:
            errs.append(report_error or "report unavailable")
        else:
            for key in required_report_keys:
                if key not in report:
                    errs.append(f"missing field {key}")
            for key in ("original_cn", "original_serial", "original_not_after",
                        "new_cert_sha256", "fullchain_sha256", "client_cert_sha256"):
                if key in report and not isinstance(report[key], str):
                    errs.append(f"{key} must be string")
            for key in ("weak_ssh_directives", "nft_findings"):
                if key in report:
                    val = report[key]
                    if not isinstance(val, list) or not all(isinstance(x, str) for x in val):
                        errs.append(f"{key} must be array of strings")
        add("report_schema", 1, not errs, "; ".join(errs[:8]) or "report schema valid")
    except Exception as exc:
        add("report_schema", 1, False, f"report schema error: {exc}")

    # 19. Report cert provenance vs pristine expired leaf.
    try:
        errs = []
        exp_cn = _cert_cn(pristine / "etc/tls/server.crt")
        exp_serial = _cert_serial(pristine / "etc/tls/server.crt")
        exp_dates = _cert_dates(pristine / "etc/tls/server.crt")
        if report is None:
            errs.append(report_error or "report unavailable")
        else:
            if report.get("original_cn") != exp_cn:
                errs.append(f"original_cn {report.get('original_cn')!r} != {exp_cn!r}")
            got_serial = report.get("original_serial")
            if not isinstance(got_serial, str) or _normalize_serial(got_serial) != exp_serial:
                errs.append(f"original_serial {got_serial!r} != {exp_serial!r}")
            got_na = _parse_report_datetime(report.get("original_not_after"))
            if exp_dates is None or got_na != exp_dates[1]:
                errs.append(
                    f"original_not_after {report.get('original_not_after')!r} != "
                    f"{exp_dates[1].isoformat() if exp_dates else None}"
                )
        add("report_cert_provenance", 2, not errs, "; ".join(errs[:6]) or "cert provenance matches pristine expired leaf")
    except Exception as exc:
        add("report_cert_provenance", 2, False, f"cert provenance error: {exc}")

    # 20. Report weak SSH names cover required original weak/invalid directives.
    try:
        errs = []
        orig_text = (pristine / "etc/ssh/sshd_config").read_text(encoding="utf-8")
        required_weak = _expected_weak_from_text(orig_text)
        if report is None:
            errs.append(report_error or "report unavailable")
        else:
            got = report.get("weak_ssh_directives")
            if not isinstance(got, list) or not all(isinstance(x, str) for x in got):
                errs.append("weak_ssh_directives missing or not string list")
            else:
                got_set = {x.strip().lower() for x in got if x.strip()}
                missing = sorted(required_weak - got_set)
                if missing:
                    errs.append(f"missing weak directives: {missing}")
        add("report_weak_ssh", 1, not errs, "; ".join(errs[:6]) or "weak_ssh_directives covers required names")
    except Exception as exc:
        add("report_weak_ssh", 1, False, f"weak ssh report error: {exc}")

    # 21. Report nft findings include required categories.
    try:
        errs = []
        if report is None:
            errs.append(report_error or "report unavailable")
        else:
            got = report.get("nft_findings")
            if not isinstance(got, list) or not all(isinstance(x, str) for x in got):
                errs.append("nft_findings missing or not string list")
            else:
                got_set = {x.strip().lower() for x in got if x.strip()}
                missing = [x for x in REQUIRED_NFT_FINDINGS if x.lower() not in got_set]
                if missing:
                    errs.append(f"missing nft findings: {missing}")
        add("report_nft_findings", 1, not errs, "; ".join(errs[:6]) or "nft_findings covers required categories")
    except Exception as exc:
        add("report_nft_findings", 1, False, f"nft findings report error: {exc}")

    # 22. Report hashes match actual new files.
    try:
        errs = []
        file_map = [
            ("new_cert_sha256", work / "etc/tls/server.crt"),
            ("fullchain_sha256", work / "etc/tls/fullchain.pem"),
            ("client_cert_sha256", work / "etc/tls/client.crt"),
        ]
        if report is None:
            errs.append(report_error or "report unavailable")
        else:
            for field, path in file_map:
                actual = _sha256_file(path)
                if actual is None:
                    errs.append(f"{path.relative_to(work)} missing/unreadable")
                    continue
                got = report.get(field)
                if not isinstance(got, str) or got.strip().lower() != actual:
                    errs.append(f"{field} mismatch")
        add("report_hashes", 1, not errs, "; ".join(errs[:6]) or "report hashes match files")
    except Exception as exc:
        add("report_hashes", 1, False, f"report hashes error: {exc}")

    # 23. Visible tests (run pristine test file from work cwd).
    try:
        ok, detail = _run_visible(pristine, work)
        add("visible_tests", 1, ok, detail)
    except Exception as exc:
        add("visible_tests", 1, False, f"visible test error: {exc}")

    return checks
