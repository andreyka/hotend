"""Harbor 0.20 agent. No model calls on the host or in the public setup phase."""

import hashlib
import json
import os
import re
import tarfile
import tempfile
from pathlib import Path

from harbor.agents.base import BaseAgent
from hotend_trace import write_trace
from run_core import AGENT, METERS

CASE = "/var/tmp/hotend"
INSTALL = """set -eu
mkdir /opt/hotend
tar --no-same-owner -xzf /tmp/hotend.tar.gz -C /opt/hotend
rm /tmp/hotend.tar.gz
chmod -R a+rX /opt/hotend
install -d -m 700 -o 61001 -g 61001 /var/tmp/hotend
chown -R 61001:61001 /work
"""
RUN = """set -eu
cd /var/tmp/hotend
chown 61001:61001 credential trial.json
chmod 600 credential trial.json
exec setpriv --reuid=61001 --regid=61001 --clear-groups --no-new-privs \
 env -i HOME=/var/tmp/hotend PATH=/usr/local/bin:/usr/bin:/bin \
 HOTEND_PYTHON=/opt/hotend/python/bin/python HOTEND_SANDBOX_BIN=/opt/hotend/hotend-sandbox \
 OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 \
 /opt/hotend/python/bin/python -EBs /opt/hotend/worker.py
"""


class HotendAgent(BaseAgent):
    def __init__(self, *args, reasoning_effort=None, **kwargs):
        super().__init__(*args, **kwargs)
        if not re.fullmatch(
            r"(openai|gemini)/[A-Za-z0-9][A-Za-z0-9_.-]*", self.model_name or ""
        ):
            raise ValueError("Expected a supported provider/model-id")
        provider = self.model_name.split("/", 1)[0]
        if self.extra_env.get(AGENT["providers"][provider][0]) != METERS[provider]:
            raise ValueError("The official BenchCAD meter is required")
        self.provider = "google" if provider == "gemini" else "openai"
        if provider == "gemini" and reasoning_effort:
            raise ValueError("Use native Gemini effort")
        self.key_var = AGENT["keys"][provider]
        if reasoning_effort not in (None, "low", "medium", "high", "xhigh", "max"):
            raise ValueError("Unsupported effort")
        self.effort = reasoning_effort
        self.bundle = Path(os.environ["HOTEND_BENCHCAD_BUNDLE"])
        with tarfile.open(self.bundle, "r:gz") as tar:
            self.info = json.load(tar.extractfile("version.json"))
        with self.bundle.open("rb") as f:
            self.digest = hashlib.file_digest(f, "sha256").hexdigest()

    @staticmethod
    def name():
        return "hotend"

    def version(self):
        return f"{self.info['version']}+{self.digest[:12]}"

    async def setup(self, environment):
        await environment.upload_file(self.bundle, "/tmp/hotend.tar.gz")
        check = f"echo '{self.digest}  /tmp/hotend.tar.gz' | sha256sum -c - || exit 1\n"
        result = await environment.exec(check + INSTALL)
        if result.return_code:
            raise RuntimeError(
                f"Could not install Hotend: {(result.stderr or result.stdout or '')[-600:]}"
            )

    async def run(self, instruction, environment, context):
        # Transfer the key only in the metered phase. Never put it in argv,
        # the Harbor job configuration, the Python model worker or /work.
        data = {
            "instruction": instruction,
            "model": self.model_name.split("/", 1)[1],
            "effort": self.effort,
        }
        if self.provider != "openai":
            data["provider"] = self.provider
        with tempfile.TemporaryDirectory() as tmp:
            trial = Path(tmp) / "trial.json"
            trial.write_text(json.dumps(data))
            await environment.upload_file(trial, f"{CASE}/trial.json")
            key = Path(tmp) / "credential"
            key.touch(mode=0o600)
            key.write_text(os.environ[self.key_var])
            await environment.upload_file(key, f"{CASE}/credential")
        result = await environment.exec(RUN, timeout_sec=28800)
        self.logs_dir.mkdir(parents=True, exist_ok=True)
        (self.logs_dir / "bundle.json").write_text(
            json.dumps(dict(self.info, sha256=self.digest))
        )
        # Keep the private Hotend trace outside the verifier's input tree.
        for name in ("result.json", "accounting.json"):
            if (await environment.exec(f"test -f {CASE}/{name}")).return_code == 0:
                await environment.download_file(f"{CASE}/{name}", self.logs_dir / name)
                (self.logs_dir / name).chmod(0o600)
        if (self.logs_dir / "result.json").exists():
            write_trace(self.logs_dir, self.version(), self.model_name)
        if result.return_code:
            raise RuntimeError(
                f"Hotend trial exited {result.return_code}: {(result.stderr or result.stdout or '')[-1200:]}"
            )
        row = json.loads((self.logs_dir / "accounting.json").read_text())
        context.n_input_tokens = row["input_tokens"]
        context.n_output_tokens = row["output_tokens"]
        context.metadata = row
