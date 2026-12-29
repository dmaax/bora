#!/usr/bin/env python3
"""Turn an oracle run (tests/parity/out/<name>) into versioned golden fixtures
(tests/fixtures/prism-12/<name>). Stdlib only; run with `python3 -I`.

Normalisation keeps everything Prism decided and drops what came from the host:
argv[0] (our fakejava path) -> <JAVA>, the bundled share dir -> <PRISM_SHARE>.
Environments are reduced to what Prism added or changed relative to the
environment of its Java checker call (which Prism runs with CleanEnviroment())."""
import json, shutil, sys
from pathlib import Path

LAUNCHER_ENV = ("INST_NAME", "INST_ID", "INST_DIR", "INST_MC_DIR", "INST_JAVA", "INST_JAVA_ARGS", "NO_COLOR",
                "MANGOHUD", "LD_PRELOAD", "DRI_PRIME", "__NV_PRIME_RENDER_OFFLOAD", "__VK_LAYER_NV_optimus",
                "__GLX_VENDOR_LIBRARY_NAME", "MESA_LOADER_DRIVER_OVERRIDE", "GALLIUM_DRIVER", "LIBGL_KOPPER_DRI2")

IGNORED_ENV = {"FAKEJAVA_OUT", "PWD", "SHLVL", "_", "OLDPWD"}

def env_delta(env: dict, baseline: dict) -> dict:
    return {k: norm(v) for k, v in sorted(env.items())
            if k not in IGNORED_ENV and (k in LAUNCHER_ENV or baseline.get(k) != v)}

def norm(s: str) -> str:
    return s.replace("/opt/prism/share/PrismLauncher/", "<PRISM_SHARE>/").replace("/opt/bora/fakejava", "<JAVA>")

def main(out: Path, dest: Path, scenario: Path):
    dest.mkdir(parents=True, exist_ok=True)
    recs = [json.loads(l) for l in (out / "fakejava.jsonl").read_text().splitlines()]
    launches = [r for r in recs if not r["checker"]]
    checks = [r for r in recs if r["checker"]]
    baseline = checks[0]["env"] if checks else {}
    golden = {
        "java_checks": [[norm(a) for a in r["argv"]] for r in checks],
        "launches": [{
            "argv": [norm(a) for a in r["argv"]],
            "cwd": r["cwd"],
            "stdin": r["stdin"],
            "env": env_delta(r["env"], baseline),
            "main_jar": r.get("main_jar"),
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
    files = ["prismlauncher.cfg", "accounts.json", "metacache"]
    inst_dirs = [p for p in (data / "instances").iterdir() if p.is_dir()]
    for inst in inst_dirs:
        for f in ("instance.cfg", "mmc-pack.json"):
            if (inst / f).exists():
                files.append(f"instances/{inst.name}/{f}")
    if (dest / "after").exists():
        shutil.rmtree(dest / "after")
    for f in files:
        (dest / "after" / f).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(data / f, dest / "after" / f)
    # Custom component patches and instance-local libraries are part of the profile.
    for inst in inst_dirs:
        for sub in ("patches", "libraries", "jarmods"):
            if (inst / sub).is_dir():
                shutil.copytree(inst / sub, dest / "after" / "instances" / inst.name / sub)
    # Files written by scenario pre-launch/post-exit commands (environment dumps).
    for name in ("prelaunch.env", "postexit.env"):
        if (out / name).exists():
            env = dict(l.split("=", 1) for l in (out / name).read_text().splitlines() if "=" in l)
            keep = env_delta(env, baseline)
            (dest / (name + ".json")).write_text(json.dumps(keep, indent=2, ensure_ascii=False) + "\n")
    # Instance tree as Prism left it (natives extraction, jar mods, created folders).
    tree = []
    for inst in inst_dirs:
        for p in sorted(inst.rglob("*")):
            rel = p.relative_to(data)
            if any(part in ("logs", "crash-reports") for part in rel.parts):
                continue
            tree.append(f"{rel}/" if p.is_dir() else f"{rel} {p.stat().st_size}")
    (dest / "instance-tree.txt").write_text("\n".join(tree) + "\n")
    # Meta version files Prism resolved the components from (data/meta is a symlink
    # to the shared cache, /cache/meta inside the container = oracle/cache/meta here).
    meta_root = data / "meta"
    if not meta_root.exists():
        meta_root = Path(__file__).resolve().parents[2] / "oracle" / "cache" / "meta"
    if (dest / "meta").exists():
        shutil.rmtree(dest / "meta")
    for inst in inst_dirs:
        pack = json.loads((inst / "mmc-pack.json").read_text())
        for c in pack["components"]:
            src = meta_root / c["uid"] / f'{c["version"]}.json'
            if src.exists():
                (dest / "meta" / c["uid"]).mkdir(parents=True, exist_ok=True)
                shutil.copyfile(src, dest / "meta" / c["uid"] / f'{c["version"]}.json')
    # Legacy asset indexes (virtual / map_to_resources) decide ${game_assets}.
    cache_root = Path(__file__).resolve().parents[2] / "oracle" / "cache"
    if (dest / "assets").exists():
        shutil.rmtree(dest / "assets")
    mc = sorted((dest / "meta" / "net.minecraft").glob("*.json")) if (dest / "meta" / "net.minecraft").exists() else []
    for m in mc:
        meta = json.loads(m.read_text())
        asset_id = (meta.get("assetIndex") or {}).get("id") or meta.get("assets")
        idx = cache_root / "assets" / "indexes" / f"{asset_id}.json"
        if asset_id and idx.exists():
            data_idx = json.loads(idx.read_text())
            if data_idx.get("virtual") or data_idx.get("map_to_resources"):
                (dest / "assets" / "indexes").mkdir(parents=True, exist_ok=True)
                shutil.copyfile(idx, dest / "assets" / "indexes" / idx.name)
    # How the scenario was run (CLI args, Java version reported by fakejava).
    args_file = scenario / "prism-args"
    jv_file = scenario / "java-version"
    host_files = scenario / "host-files"
    (dest / "scenario.json").write_text(json.dumps({
        "prism_args": args_file.read_text().split() if args_file.exists() else ["--profile", "MockPlayer"],
        "java_version": jv_file.read_text().strip() if jv_file.exists() else "21.0.5",
        # Paths outside the data dir that existed in the container (native lib overrides).
        "host_files": host_files.read_text().split() if host_files.exists() else [],
        # QGuiApplication::primaryScreen()->availableSize() under QT_QPA_PLATFORM=offscreen.
        "screen_available_size": [800, 800],
    }, indent=2) + "\n")
    if (dest / "before").exists():
        shutil.rmtree(dest / "before")
    shutil.copytree(scenario / "data", dest / "before")
    print(f"wrote {dest}: {len(launches)} launch(es), {len(checks)} java check(s), {len(auth)} auth request(s)")

if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
