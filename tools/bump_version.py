"""Tăng version của Downloader Hub ở mọi nơi cùng lúc.

Version nằm ở 4 tệp, phải luôn khớp nhau:
  app/src-tauri/tauri.conf.json   (nguồn chính: tên bộ cài, CI đọc ở đây; bundle.windows.wix.version
                                   là x.y.z vì MSI không nhận hậu tố -beta)
  app/src-tauri/Cargo.toml        (env!("CARGO_PKG_VERSION") hiện trong app và /ping)
  app/package.json
  extension/manifest.json         (Chrome chỉ nhận số dạng 1-4 phần số, không có -beta)

Dùng:
  python tools/bump_version.py                  # in version hiện tại, kiểm 4 tệp khớp nhau
  python tools/bump_version.py patch|minor|major [--tag]
  python tools/bump_version.py 0.3.0-beta [--tag]

--tag: cây git phải sạch; tự commit "Version x.y.z" và gắn tag annotated vx.y.z (không push).
"""
from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

for _s in (sys.stdout, sys.stderr):
    _s.reconfigure(encoding="utf-8", errors="replace")  # console Windows cp1252

ROOT = Path(__file__).resolve().parent.parent
TAURI = ROOT / "app/src-tauri/tauri.conf.json"
CARGO = ROOT / "app/src-tauri/Cargo.toml"
CARGO_LOCK = ROOT / "app/src-tauri/Cargo.lock"
PKG = ROOT / "app/package.json"
PKG_LOCK = ROOT / "app/package-lock.json"
MANIFEST = ROOT / "extension/manifest.json"

SEMVER = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$")


WIX = re.compile(r'("wix"\s*:\s*\{\s*"version"\s*:\s*")([^"]+)(")')


def read_versions() -> dict[str, str]:
    wix = WIX.search(TAURI.read_text("utf-8"))
    cargo = re.search(r'(?m)^\[package\][^\[]*?^version\s*=\s*"([^"]+)"', CARGO.read_text("utf-8"), re.S)
    return {
        "tauri.conf.json": json.loads(TAURI.read_text("utf-8"))["version"],
        "Cargo.toml": cargo.group(1) if cargo else "?",
        "package.json": json.loads(PKG.read_text("utf-8"))["version"],
        "manifest.json": json.loads(MANIFEST.read_text("utf-8"))["version"],
        "tauri.conf.json wix": wix.group(2) if wix else "?",
    }


def ext_version(v: str) -> str:
    """Chrome manifest không nhận hậu tố -beta: chỉ giữ x.y.z."""
    return SEMVER.match(v).expand(r"\1.\2.\3")


def check_consistent() -> str:
    vs = read_versions()
    main = vs["tauri.conf.json"]
    bad = {k: v for k, v in vs.items() if (ext_version(main) if k in ("manifest.json", "tauri.conf.json wix") else main) != v}
    if bad:
        print(f"Version không khớp (chuẩn: tauri.conf.json = {main}):")
        for k, v in bad.items():
            print(f"  {k}: {v}")
        sys.exit(1)
    return main


def next_version(cur: str, level: str) -> str:
    m = SEMVER.match(cur)
    major, minor, patch, pre = int(m[1]), int(m[2]), int(m[3]), m[4]
    if level == "major":
        return f"{major + 1}.0.0"
    if level == "minor":
        return f"{major}.{minor + 1}.0"
    if level == "patch":
        # 0.3.0-beta -> patch -> 0.3.0 (lên chính thức)
        return f"{major}.{minor}.{patch}" if pre else f"{major}.{minor}.{patch + 1}"
    if not SEMVER.match(level):
        sys.exit(f"Không hiểu '{level}': dùng patch|minor|major hoặc số x.y.z[-pre]")
    return level


def replace_json_version(path: Path, new: str) -> None:
    text = path.read_text("utf-8")
    text2, n = re.subn(r'("version"\s*:\s*")[^"]+(")', rf"\g<1>{new}\g<2>", text, count=1)
    if n != 1:
        sys.exit(f"Không tìm thấy \"version\" trong {path}")
    path.write_text(text2, "utf-8", newline="")


def write_versions(new: str) -> None:
    replace_json_version(TAURI, new)
    t = TAURI.read_text("utf-8")
    t, n = WIX.subn(rf"\g<1>{ext_version(new)}\g<3>", t, count=1)
    if n != 1:
        sys.exit(f"Không tìm thấy bundle.windows.wix.version trong {TAURI}")
    TAURI.write_text(t, "utf-8", newline="")
    replace_json_version(PKG, new)
    replace_json_version(MANIFEST, ext_version(new))
    text = CARGO.read_text("utf-8")
    text = re.sub(r'(?m)(^\[package\][^\[]*?^version\s*=\s*")[^"]+(")', rf"\g<1>{new}\g<2>", text, count=1, flags=re.S)
    CARGO.write_text(text, "utf-8", newline="")
    # Cargo.lock: dòng version ngay sau name = "downloader-hub"
    if CARGO_LOCK.exists():
        t = CARGO_LOCK.read_text("utf-8")
        t = re.sub(r'(name = "downloader-hub"\r?\nversion = ")[^"]+(")', rf"\g<1>{new}\g<2>", t, count=1)
        CARGO_LOCK.write_text(t, "utf-8", newline="")
    # package-lock.json: hai chỗ đầu tệp (gốc và packages[""])
    if PKG_LOCK.exists():
        t = PKG_LOCK.read_text("utf-8")
        t = re.sub(r'("version"\s*:\s*")[^"]+(")', rf"\g<1>{new}\g<2>", t, count=2)
        PKG_LOCK.write_text(t, "utf-8", newline="")


def git(*args: str, check: bool = True) -> str:
    r = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    if check and r.returncode:
        sys.exit(f"git {' '.join(args)} lỗi:\n{r.stderr}")
    return r.stdout.strip()


def main() -> None:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    tag = "--tag" in sys.argv
    cur = check_consistent()
    if not args:
        print(cur)
        return
    new = next_version(cur, args[0])
    if tag and git("status", "--porcelain"):
        sys.exit("Cây git chưa sạch: commit hoặc cất thay đổi trước khi --tag.")
    if tag and git("tag", "-l", f"v{new}"):
        sys.exit(f"Tag v{new} đã có.")
    if new == cur:
        # bản phát hành đầu tiên (hoặc gắn tag cho version đang có): chỉ gắn tag
        if tag:
            git("tag", "-a", f"v{new}", "-m", f"Version {new}")
            print(f"Đã gắn tag v{new} lên HEAD (chưa push).")
        else:
            print(f"Version đang là {cur}, không đổi.")
        return
    write_versions(new)
    check_consistent()
    print(f"{cur} -> {new}")
    if tag:
        files = [str(p.relative_to(ROOT)) for p in (TAURI, CARGO, CARGO_LOCK, PKG, PKG_LOCK, MANIFEST) if p.exists()]
        git("add", *files)
        git("commit", "-m", f"Version {new}")
        git("tag", "-a", f"v{new}", "-m", f"Version {new}")
        print(f"Đã commit và gắn tag v{new} (chưa push).")


if __name__ == "__main__":
    main()
