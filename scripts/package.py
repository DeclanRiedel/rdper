#!/usr/bin/env python3
"""Package the current native release. No downloads or signing credentials."""
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile

repo = Path(__file__).resolve().parents[1]
version = re.search(r'^version\s*=\s*"([^"]+)"', (repo / "Cargo.toml").read_text(), re.MULTILINE).group(1)
tag = os.environ.get("GITHUB_REF_NAME", "")
if os.environ.get("GITHUB_REF_TYPE") == "tag" and tag != f"v{version}":
    raise SystemExit("Release tag must match Cargo.toml version")
system = platform.system().lower()
arch = {"amd64": "x86_64", "aarch64": "arm64"}.get(platform.machine().lower(), platform.machine().lower())
name = f"rdper-{version}-{system}-{arch}"
binary = repo / "target/release" / ("rdper.exe" if system == "windows" else "rdper")
if not binary.is_file():
    raise SystemExit("Build native release before packaging")
output = repo / "dist"
output.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix="rdper-package-") as temporary:
    stage = Path(temporary) / name
    stage.mkdir()
    if system == "darwin":
        bundle = stage / "rdper.app/Contents"
        (bundle / "MacOS").mkdir(parents=True)
        (bundle / "Resources").mkdir()
        shutil.copy2(binary, bundle / "MacOS/rdper")
        with (bundle / "Info.plist").open("wb") as file:
            plistlib.dump({"CFBundleExecutable": "rdper", "CFBundleIdentifier": "io.github.rdper",
                          "CFBundleName": "rdper", "CFBundlePackageType": "APPL",
                          "CFBundleShortVersionString": version, "CFBundleVersion": version,
                          "NSHighResolutionCapable": True, "LSMinimumSystemVersion": "13.0"}, file)
        (stage / "Applications").symlink_to("/Applications")
        docs = stage / "rdper.app/Contents/Resources"
    elif system == "windows":
        shutil.copy2(binary, stage / "rdper.exe")
        shutil.copy2(repo / "scripts/install.ps1", stage / "install.ps1")
        docs = stage
    else:
        (stage / "bin").mkdir()
        shutil.copy2(binary, stage / "bin/rdper")
        for source, dest in [("assets/rdper.desktop", "share/applications/rdper.desktop"),
                             ("assets/rdper.svg", "share/icons/hicolor/scalable/apps/rdper.svg")]:
            target = stage / dest
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(repo / source, target)
        shutil.copy2(repo / "scripts/install.sh", stage / "install.sh")
        docs = stage / "share/doc/rdper"
    docs.mkdir(parents=True, exist_ok=True)
    for file in ["LICENSE", "README.md", "SECURITY.md"]:
        shutil.copy2(repo / file, docs / file)
    licenses = docs / "licenses"
    licenses.mkdir()
    shutil.copy2(repo / "assets/icons/LICENSE.qlementine-icons", licenses)
    shutil.copy2(repo / "assets/fonts/Inter-LICENSE.txt", licenses)
    shutil.copytree(repo / "vendor/iso7816", licenses / "iso7816", ignore=shutil.ignore_patterns("src", "Cargo.toml"))
    if system == "darwin":
        subprocess.run(["codesign", "--force", "--deep", "--sign", "-", str(stage / "rdper.app")], check=True)
        subprocess.run(["hdiutil", "create", "-volname", f"rdper {version}", "-srcfolder", str(stage),
                        "-ov", "-format", "UDZO", str(output / f"{name}.dmg")], check=True)
    elif system == "windows":
        with zipfile.ZipFile(output / f"{name}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
            for path in sorted(stage.rglob("*")):
                if path.is_file():
                    archive.write(path, path.relative_to(stage.parent))
    else:
        with tarfile.open(output / f"{name}.tar.gz", "w:gz") as archive:
            archive.add(stage, arcname=name)
        deb = Path(temporary) / "deb"
        shutil.copytree(stage / "bin", deb / "usr/bin")
        shutil.copytree(stage / "share", deb / "usr/share")
        (deb / "DEBIAN").mkdir()
        deb_arch = {"x86_64": "amd64", "arm64": "arm64"}[arch]
        versions = re.findall(r'GLIBC_(\d+)\.(\d+)', subprocess.check_output(['readelf', '--version-info', str(binary)], text=True))
        glibc = '.'.join(map(str, max((int(major), int(minor)) for major, minor in versions)))
        (deb / "DEBIAN/control").write_text(
            f"Package: rdper\nVersion: {version}\nArchitecture: {deb_arch}\n"
            "Maintainer: rdper contributors\nSection: net\nPriority: optional\n"
            f"Depends: libc6 (>= {glibc}), libgcc-s1, libgl1, libegl1, libx11-6, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libwayland-client0\n"
            "Description: Minimal native RDP client\n")
        subprocess.run(["dpkg-deb", "--root-owner-group", "--build", str(deb), str(output / f"{name}.deb")], check=True)
checksums = []
for path in sorted(output.glob(f"{name}.*")):
    if path.suffix != ".sha256":
        digest = hashlib.sha256()
        with path.open('rb') as file:
            for chunk in iter(lambda: file.read(1024 * 1024), b''):
                digest.update(chunk)
        checksums.append(f"{digest.hexdigest()}  {path.name}\n")
(output / f"{name}.sha256").write_text("".join(checksums))
print(f"Packaged {name} in {output}")
