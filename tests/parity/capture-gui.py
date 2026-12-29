#!/usr/bin/env python3
"""Turn a GUI oracle run (tests/parity/run-gui.sh) into golden fixtures:
  python3 -I tests/parity/capture-gui.py <out> <dest> <scenario>
dest/input     the files the scenario made for Prism (prepare.py)
dest/before    the scenario's data template
dest/after     instances/ (every file; .tmp staging left out), icons/, and home/
               (desktop entries, applications menu) as Prism left them
dest/tree.txt  those files with their sizes (and, under home/, their modes)
dest/errors/   the text of error boxes the scenario copied (<case>.error)
dest/info/     the text of information boxes it copied (<case>.info)"""
import shutil, sys
from pathlib import Path

def copytree(src: Path, dst: Path, skip=()):
    for p in sorted(src.rglob("*")):
        rel = p.relative_to(src)
        if rel.parts[0] in skip or p.is_dir():
            continue
        (dst / rel).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(p, dst / rel)

def main(out: Path, dest: Path, scenario: Path):
    for sub in ("input", "before", "after", "errors", "info"):
        if (dest / sub).exists():
            shutil.rmtree(dest / sub)
    dest.mkdir(parents=True, exist_ok=True)
    copytree(out / "input", dest / "input")
    copytree(scenario / "data", dest / "before")
    data = out / "data"
    copytree(data / "instances", dest / "after" / "instances", skip=(".tmp", ".keep"))
    if (data / "icons").is_dir():
        copytree(data / "icons", dest / "after" / "icons")
    copytree(out / "home", dest / "after" / "home")
    tree = []
    for p in sorted((dest / "after").rglob("*")):
        rel = p.relative_to(dest / "after")
        if p.is_dir():
            tree.append(f"{rel}/")
        elif rel.parts[0] == "home":
            mode = (out / rel).stat().st_mode & 0o777
            tree.append(f"{rel} {p.stat().st_size} {mode:o}")
        else:
            tree.append(f"{rel} {p.stat().st_size}")
    (dest / "tree.txt").write_text("\n".join(tree) + "\n")
    for e in sorted(out.glob("*.error")):
        (dest / "errors").mkdir(exist_ok=True)
        shutil.copyfile(e, dest / "errors" / e.name)
    for e in sorted(out.glob("*.info")):
        (dest / "info").mkdir(exist_ok=True)
        shutil.copyfile(e, dest / "info" / e.name)
    print(f"wrote {dest}: {len(tree)} entries, {len(list(out.glob('*.error')))} error(s)")

if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
