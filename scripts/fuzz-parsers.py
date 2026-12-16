#!/usr/bin/env python3
"""Run an existing parser-test binary with no network and bounded writable scratch."""
import argparse
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
source = parser.add_mutually_exclusive_group(required=True)
source.add_argument("--binary", type=Path)
source.add_argument("--artifacts", type=Path)
parser.add_argument("--iterations", type=int, default=250_000)
parser.add_argument("--seed", type=int, default=12345)
args = parser.parse_args()
if not 1 <= args.iterations <= 1_000_000 or not 0 <= args.seed < 2**64:
    parser.error("iterations must be 1..1000000 and seed must be an unsigned 64-bit integer")
if args.artifacts:
    if args.artifacts.stat().st_size > 8 * 1024 * 1024:
        parser.error("artifact manifest exceeds 8 MiB")
    items = [json.loads(line) for line in args.artifacts.read_text().splitlines() if line.startswith("{")]
    binaries = [item["executable"] for item in items if item.get("reason") == "compiler-artifact" and item.get("profile", {}).get("test") and item.get("target", {}).get("name") == "rdper" and item.get("executable")]
    if len(binaries) != 1:
        parser.error("manifest must identify exactly one rdper test binary")
    args.binary = Path(binaries[0])
binary = args.binary.resolve(strict=True)
metadata = binary.stat()
if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > 256 * 1024 * 1024:
    parser.error("test binary must be a regular file below 256 MiB")
if not shutil.which("bwrap"):
    parser.error("bubblewrap is required; there is no unsandboxed fallback")
namespace = Path("/proc/self/ns/net").stat().st_ino
payload = """
import os
from pathlib import Path
assert Path('/proc/self/ns/net').stat().st_ino != int(os.environ.pop('RDPER_HOST_NETNS'))
assert not Path('/run/user').exists() and not Path('/dev/input').exists()
assert not any(key in os.environ for key in ('DISPLAY','WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','HYPRLAND_INSTANCE_SIGNATURE'))
Path('/scratch/home').mkdir()
Path('/scratch/tmp').mkdir()
os.execv('/test/rdper',['/test/rdper','fuzzing::','--nocapture','--test-threads=1'])
"""
command = [
    "bwrap", "--unshare-all", "--unshare-user", "--new-session", "--die-with-parent", "--disable-userns", "--cap-drop", "ALL",
    "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
    "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
    "--proc", "/proc", "--dev", "/dev", "--remount-ro", "/dev", "--dir", "/run",
    "--size", "67108864", "--tmpfs", "/scratch", "--symlink", "/scratch/tmp", "/tmp",
    "--dir", "/test", "--ro-bind", str(binary), "/test/rdper", "--clearenv",
]
for key, value in {
    "PATH": "/usr/bin", "HOME": "/scratch/home", "TMPDIR": "/scratch/tmp", "LC_ALL": "C.UTF-8",
    "RDPER_FUZZ_ITERATIONS": str(args.iterations), "RDPER_FUZZ_SEED": str(args.seed),
    "RDPER_HOST_NETNS": str(namespace), "PYTHONDONTWRITEBYTECODE": "1",
}.items():
    command += ["--setenv", key, value]
command += [
    "--remount-ro", "/", "--chdir", "/scratch", "/usr/bin/prlimit", "--as=1073741824", "--cpu=180",
    "--nproc=256", "--nofile=256", "--fsize=16777216", "--core=0", "--",
    "/usr/bin/python3", "-c", payload,
]
try:
    result = subprocess.run(command, timeout=240, check=False)
except subprocess.TimeoutExpired:
    raise SystemExit("Parser campaign exceeded its four-minute wall-clock limit") from None
raise SystemExit(result.returncode)
