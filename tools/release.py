"""Pipeline phát hành Downloader Hub.

  python tools/release.py            # kiểm tra, dựng thử trên máy, push nhánh + tag -> GitHub Actions dựng draft release
  python tools/release.py --check    # chỉ kiểm tra, không dựng, không push
  python tools/release.py --notes    # in commit kể từ bản phát hành trước (để soạn release note)
  python tools/release.py --skip-build   # bỏ bước dựng thử trên máy

Kiểm tra trước khi push:
  1. 4 tệp version khớp nhau (tools/bump_version.py).
  2. Cây git sạch, đang ở nhánh main.
  3. Có tag v<version>; sau tag chỉ đổi tools/, docs/, CLAUDE.md, AGENTS.md, .claude/, .github/
     (đổi gì khác thì phải tăng version trước).
  4. Có docs/release-notes/v<version>.md (CI dùng làm nội dung release). Chưa có thì tạo bản nháp và dừng.
  5. Có remote origin.
Dựng thử: cargo test + npm run build (bắt lỗi trước khi tốn một lượt CI).
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

for _s in (sys.stdout, sys.stderr):
    _s.reconfigure(encoding="utf-8", errors="replace")  # console Windows cp1252

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bump_version  # noqa: E402

ROOT = bump_version.ROOT
NOTES_DIR = ROOT / "docs/release-notes"
SAFE_AFTER_TAG = ("tools/", "docs/", "CLAUDE.md", "AGENTS.md", ".claude/", ".github/", "README.md")


def git(*args: str, check: bool = True) -> str:
    r = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    if check and r.returncode:
        sys.exit(f"git {' '.join(args)} lỗi:\n{r.stderr.strip()}")
    return r.stdout.strip()


def ver_key(v: str):
    m = bump_version.SEMVER.match(v)
    # bản chính thức đứng sau bản -beta cùng số
    return (int(m[1]), int(m[2]), int(m[3]), 1 if m[4] is None else 0, m[4] or "")


def previous_tag(version: str) -> str | None:
    tags = [t[1:] for t in git("tag", "-l", "v*").split() if bump_version.SEMVER.match(t[1:])]
    older = sorted((t for t in tags if ver_key(t) < ver_key(version)), key=ver_key)
    # release note tính từ bản chính thức trước (bỏ qua các bản -beta)
    stable = [t for t in older if "-" not in t]
    pick = stable or older
    return f"v{pick[-1]}" if pick else None


def commits_since(version: str) -> list[str]:
    prev = previous_tag(version)
    rng = f"{prev}..HEAD" if prev else "HEAD"
    out = git("log", "--no-merges", "--format=%h %s", rng, check=False)
    return [l for l in out.splitlines() if l and not l.split(" ", 1)[1].startswith("Version ")]


def draft_notes(version: str) -> str:
    lines = "\n".join(f"<!-- {c} -->" for c in commits_since(version)) or "<!-- (chưa có commit) -->"
    return (
        f"<!-- Bản nháp do tools/release.py tạo. Viết lại cho người dùng rồi xoá mọi dòng chú thích. -->\n"
        f"{lines}\n\n"
        f"## Có gì mới\n\n- ...\n\n"
        f"## What's new\n\n- ...\n"
    )


def check(version: str) -> list[str]:
    errors = []
    if git("status", "--porcelain"):
        errors.append("Cây git chưa sạch.")
    branch = git("rev-parse", "--abbrev-ref", "HEAD", check=False)
    if branch != "main":
        errors.append(f"Đang ở nhánh '{branch}', phải phát hành từ main.")
    tag = f"v{version}"
    if not git("tag", "-l", tag):
        errors.append(f"Chưa có tag {tag}: chạy `python tools/bump_version.py <patch|minor|major> --tag`.")
    else:
        changed = git("diff", "--name-only", f"{tag}..HEAD").splitlines()
        risky = [f for f in changed if not f.startswith(SAFE_AFTER_TAG)]
        if risky:
            errors.append(f"Sau tag {tag} có thay đổi tới tay người dùng, phải tăng version trước:\n    "
                          + "\n    ".join(risky[:15]))
    note = NOTES_DIR / f"v{version}.md"
    if not note.exists():
        NOTES_DIR.mkdir(parents=True, exist_ok=True)
        note.write_text(draft_notes(version), "utf-8")
        errors.append(f"Chưa có release note: đã tạo bản nháp {note.relative_to(ROOT)}. Viết lại, commit rồi chạy lại.")
    else:
        text = note.read_text("utf-8")
        if "<!--" in text or "- ..." in text:
            errors.append(f"{note.relative_to(ROOT)} còn dòng nháp (<!-- --> hoặc '- ...').")
        if not re.search(r"(?m)^## ", text):
            errors.append(f"{note.relative_to(ROOT)} cần mục '## Có gì mới' và '## What's new'.")
    if not git("remote", check=False):
        errors.append("Chưa có remote origin: `git remote add origin git@github.com:<owner>/downloader-hub.git`.")
    return errors


def run(cmd: list[str], cwd: Path) -> None:
    print(f"\n$ {' '.join(cmd)}  (trong {cwd.relative_to(ROOT) or '.'})", flush=True)
    r = subprocess.run(cmd, cwd=cwd, shell=sys.platform == "win32")
    if r.returncode:
        sys.exit(f"Lỗi khi chạy: {' '.join(cmd)}")


def main() -> None:
    version = bump_version.check_consistent()
    if "--notes" in sys.argv:
        prev = previous_tag(version)
        print(f"Commit kể từ {prev or '(đầu repo)'} tới HEAD (version {version}):")
        print("\n".join(commits_since(version)) or "(không có)")
        return

    print(f"== Phát hành v{version}")
    errors = check(version)
    if errors:
        print("Chưa phát hành được:")
        for e in errors:
            print(f"  - {e}")
        sys.exit(1)
    print("Kiểm tra: đạt.")
    if "--check" in sys.argv:
        return

    if "--skip-build" not in sys.argv:
        run(["cargo", "test", "--quiet"], ROOT / "app/src-tauri")
        run(["npm", "run", "build"], ROOT / "app")

    run(["git", "push", "origin", "main"], ROOT)
    run(["git", "push", "origin", f"v{version}"], ROOT)
    print(f"\nĐã push tag v{version}. GitHub Actions đang dựng draft release.")
    print("Theo dõi: gh run watch  |  Xem draft: gh release view v" + version)
    print("== Xong")


if __name__ == "__main__":
    main()
