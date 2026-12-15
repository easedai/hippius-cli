# hippius-sandbox (Official Python SDK)

Typed, zero-dependency Python client for Hippius Confidential Sandboxes, wrapping the `hippius` binary so every command, background job, file transfer, and execution receipt automatically verifies the sandbox's AMD SEV-SNP hardware attestation chain (`ARK -> ASK -> VCEK -> report`) and communicates end-to-end encrypted over pinned TLS 1.3 Ed25519 RA-TLS mTLS.

## Prerequisites

Install the `hippius` CLI binary, from the first release after `0.28.0` on (`0.28.0` and earlier installed `hipc`), from PyPI, Homebrew, or the signed installer:

```sh
pip install --upgrade hippius
# or with uv / pipx:
uv tool install hippius
# or with Homebrew:
brew trust thenervelab/tap && brew install thenervelab/tap/hippius
# or with the signed release installer:
curl -q --proto '=https' --tlsv1.2 -fsSL https://github.com/thenervelab/hippius-cli/releases/latest/download/install.sh | sh
```

## Install

Install `hippius-sandbox` directly from GitHub:

```sh
pip install "git+https://github.com/thenervelab/hippius-cli.git@v0.28.0#subdirectory=sdk/python"
```

## Quick Start

```python
from hippius_sandbox import Sandbox

with Sandbox.create(template="python-3.12", flavor="nano", ttl=900) as sbx:
    res = sbx.exec(["python3", "-c", "print(6 * 7)"], receipt_out="receipt.json")
    print(res.stdout)  # "42\n"

    verdict = Sandbox.verify_receipt("receipt.json")
    assert verdict.verified

    job = sbx.exec_detach(["python3", "-m", "http.server", "8000"], cwd="/workspace")
    print(job.job_id, job.pid)
    sbx.kill_job(job.job_id)
```
