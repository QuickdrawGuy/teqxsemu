"""Fail if any upstream file or original dependency resolution has changed."""
import hashlib
import json
from pathlib import Path
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def git(*args):
    return subprocess.check_output(["git", "-C", str(ROOT), *args])


def normalized(package, packages):
    result = dict(package)
    resolved = []
    for dependency in result.pop("dependencies", []):
        parts = dependency.split(" ", 2)
        matches = [p for p in packages if p["name"] == parts[0]
                   and (len(parts) < 2 or p["version"] == parts[1])
                   and (len(parts) < 3 or p.get("source") == parts[2][1:-1])]
        assert len(matches) == 1, (dependency, matches)
        item = matches[0]
        resolved.append((item["name"], item["version"], item.get("source", "")))
    result["dependencies"] = sorted(resolved)
    return result


def main():
    upstream = json.loads((ROOT / "XSEMU_UPSTREAM.json").read_text())
    base = upstream["commit"]
    subprocess.run(["git", "-C", str(ROOT), "merge-base", "--is-ancestor", base, "HEAD"], check=True)
    original = {}
    native_eol = 0
    for item in git("ls-tree", "-rz", base).split(b"\0"):
        if not item:
            continue
        metadata, filename = item.split(b"\t", 1)
        mode, kind, sha = metadata.split()
        name = filename.decode()
        assert kind == b"blob", f"Unexpected upstream object: {name}"
        original[name] = sha.decode()
        if name == "Cargo.lock":
            continue
        path = ROOT / name
        assert path.is_file() and not path.is_symlink(), f"Missing/replaced upstream file: {name}"
        content = path.read_bytes()
        blob = b"blob " + str(len(content)).encode() + b"\0" + content
        if hashlib.sha1(blob).hexdigest() != sha.decode():
            # Upstream scripts/mods/.gitattributes explicitly checks .cmd files
            # out as CRLF. Accept only that exact declared checkout transform.
            attribute = git("check-attr", "eol", "--", name).decode().strip()
            expected = git("show", f"{base}:{name}")
            assert attribute.endswith(": eol: crlf") and b"\r\n" not in expected \
                and content == expected.replace(b"\n", b"\r\n"), f"Upstream file changed: {name}"
            native_eol += 1
    old = tomllib.loads(git("show", f"{base}:Cargo.lock").decode())["package"]
    new = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    lookup = {(p["name"], p["version"], p.get("source")): p for p in new}
    for package in old:
        key = (package["name"], package["version"], package.get("source"))
        assert key in lookup, f"Original dependency removed: {key}"
        assert normalized(package, old) == normalized(lookup[key], new), f"Original dependency changed: {key}"
    allowed = ("apps/victory/", "crates/victory-formats/", "xsemu/")
    single = {"README_XSEMU.md", "XSEMU_UPSTREAM.json", ".github/workflows/xsemu.yml", ".xsemu-source.patch"}
    for name in git("ls-files", "-z").decode().split("\0"):
        if name and name not in original:
            assert name.startswith(allowed) or name in single, f"Unrelated addition: {name}"
    required = ["Cargo.toml", "Cargo.lock", "apps/victory/Cargo.toml", "apps/victory/src/main.rs", "crates/victory-formats/Cargo.toml"]
    assert all((ROOT / p).is_file() for p in required), "XSEmu importer contract is incomplete"
    assert "cache: bool" not in (ROOT / "apps/victory/src/main.rs").read_text()
    print(f"PASS: all {len(original) - 1} original tracked files preserved ({native_eol} declared CRLF checkouts); all {len(old)} original dependency entries preserved.")
    print(f"PASS: XSEmu importer paths present; native engine, desktop UI, settings, presets and shaders unchanged ({base[:12]}).")


if __name__ == "__main__":
    main()
