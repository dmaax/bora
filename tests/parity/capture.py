#!/usr/bin/env python3
"""Turn an oracle run (tests/parity/out/<name>) into versioned golden fixtures
(tests/fixtures/prism-12/<name>). Stdlib only; run with `python3 -I`.

Normalisation keeps everything Prism decided and drops what came from the host:
argv[0] (our fakejava path) -> <JAVA>, the bundled NewLaunch.jar path -> <NEWLAUNCH>,
environment reduced to the variables Prism itself sets for the game."""
import json, shutil, sys
from pathlib import Path

LAUNCHER_ENV = ("INST_NAME", "INST_ID", "INST_DIR", "INST_MC_DIR", "INST_JAVA", "INST_JAVA_ARGS", "NO_COLOR",
                "MANGOHUD", "LD_PRELOAD", "DRI_PRIME", "__NV_PRIME_RENDER_OFFLOAD", "__VK_LAYER_NV_optimus",
                "__GLX_VENDOR_LIBRARY_NAME", "MESA_LOADER_DRIVER_OVERRIDE", "GALLIUM_DRIVER", "LIBGL_KOPPER_DRI2")

def norm(s: str) -> str:
    return s.replace("/opt/prism/share/PrismLauncher/", "<PRISM_SHARE>/").replace("/opt/rl/fakejava", "<JAVA>")

def main(out: Path, dest: Path, scenario: Path):
    dest.mkdir(parents=True, exist_ok=True)
    recs = [json.loads(l) for l in (out / "fakejava.jsonl").read_text().splitlines()]
    launches = [r for r in recs if not r["checker"]]
    checks = [r for r in recs if r["checker"]]
    golden = {
        "java_checks": [[norm(a) for a in r["argv"]] for r in checks],
        "launches": [{
            "argv": [norm(a) for a in r["argv"]],
            "cwd": r["cwd"],
            "stdin": r["stdin"],
            "env": {k: norm(v) for k, v in sorted(r["env"].items()) if k in LAUNCHER_ENV},
        } for r in launches],
        "prism_exit": (out / "prism.exit").read_text().strip(),
    }
    (dest / "launch.json").write_text(json.dumps(golden, indent=2, ensure_ascii=False) + "\n")
    auth = []
    for l in (out / "auth.jsonl").read_text().splitlines():
        r = json.loads(l)
        if r["host"] == "localhost" or r.get("headers") and any(k.lower() == "user-agent" and v.startswith("curl/") for k, v in r["headers"]):
            continue
        auth.append({"method": r["method"], "host": r["host"], "path": r["path"].split("?")[0],
                     "headers": sorted([k, v] for k, v in r["headers"] if k.lower() in ("content-type", "accept", "x-xbl-contract-version", "authorization")),
                     "body": r["body"], "status": r["status"]})
    (dest / "auth-requests.json").write_text(json.dumps(auth, indent=2) + "\n")
    data = out / "data"
    files = ["prismlauncher.cfg", "accounts.json"]
    inst_dirs = [p for p in (data / "instances").iterdir() if p.is_dir()]
    for inst in inst_dirs:
        for f in ("instance.cfg", "mmc-pack.json"):
            if (inst / f).exists():
                files.append(f"instances/{inst.name}/{f}")
    for f in files:
        (dest / "after" / f).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(data / f, dest / "after" / f)
    if (dest / "before").exists():
        shutil.rmtree(dest / "before")
    shutil.copytree(scenario / "data", dest / "before")
    print(f"wrote {dest}: {len(launches)} launch(es), {len(checks)} java check(s), {len(auth)} auth request(s)")

if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
