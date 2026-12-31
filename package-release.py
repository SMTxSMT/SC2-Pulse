"""Assemble one Windows release from a locked Cargo build. Requires Python 3.9+."""
import hashlib
import re
from pathlib import Path
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED

root = Path(__file__).resolve().parent
manifest = (root / "Cargo.toml").read_text(encoding="utf-8")
version = re.search(r'^version\s*=\s*"([^"]+)"', manifest, re.M).group(1)
if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?", version):
    raise SystemExit("Invalid release version")
name = "SC2Haptics-" + version
output = root / "dist"
output.mkdir(exist_ok=True)
archive = output / (name + ".zip")
checksum = output / (archive.name + ".sha256")
if archive.exists() or checksum.exists():
    raise SystemExit("Release already exists. Move it aside or choose a new version.")
members = {}
def add(key, path):
    if path.is_symlink() or not path.is_file():
        raise SystemExit(f"Expected a regular file: {path}")
    members[key] = path.read_bytes()

for path in ("Cargo.toml", "Cargo.lock", ".cargo/config.toml", "README.md", "LICENSE.txt",
             "REPORTING.md", "build-package.sh", "package-release.py", ".gitignore", ".gitattributes",
             "package/SC2Haptics.ini", "package/README.txt", "package/THIRD-PARTY.txt",
             "tests-harness/harness.rs", "tests-harness/run.sh"):
    add("source/" + path, root / path)
for path in (root / "src").rglob("*.rs"):
    add("source/" + path.relative_to(root).as_posix(), path)
add("mods/SC2Haptics.dll", root / "target/release/SC2Haptics.dll")
members["mods/SC2Haptics.ini"] = members["source/package/SC2Haptics.ini"]
for doc in ("README.txt", "THIRD-PARTY.txt"):
    members[doc] = members["source/package/" + doc]
members["LICENSE.txt"] = members["source/LICENSE.txt"]
if not members["mods/SC2Haptics.dll"].startswith(b"MZ"):
    raise SystemExit("Invalid DLL")
if version.encode() not in members["README.txt"].splitlines()[0]:
    raise SystemExit("Update the player README version before packaging")
if "source/src/lib.rs" not in members:
    raise SystemExit("Missing Rust source")
def digest(data):
    return hashlib.sha256(data).hexdigest()

members["SHA256SUMS.txt"] = "".join(
    f"{digest(data)}  {path}\n" for path, data in sorted(members.items())
).encode()
with ZipFile(archive, "x") as z:
    for path, data in sorted(members.items()):
        item = ZipInfo(f"{name}/{path}")
        item.create_system = 3
        item.external_attr = (0o100755 if path.endswith(".sh") else 0o100644) << 16
        z.writestr(item, data, compress_type=ZIP_DEFLATED, compresslevel=9)
with ZipFile(archive) as z:
    if z.testzip() or len(z.namelist()) != len(members):
        raise SystemExit("ZIP verification failed")
    for path, data in members.items():
        if z.read(f"{name}/{path}") != data:
            raise SystemExit(f"Verification failed: {path}")
value = digest(archive.read_bytes())
checksum.write_bytes(f"{value}  {archive.name}\n".encode("ascii"))
print(f"{archive.name}: {len(members)} files verified\nSHA-256: {value}")
