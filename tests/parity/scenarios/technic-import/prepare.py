"""Builds the Technic zips the scenario imports (tiny, synthetic) into <out>/input.
Fixed timestamps so the zips are the same on every run."""
import io, sys, zipfile
from pathlib import Path

DATE = (2020, 1, 1, 0, 0, 0)

def zip_bytes(entries):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in entries:
            z.writestr(zipfile.ZipInfo(name, DATE), data)
    return buf.getvalue()

CASES = {
    # bin/version.json, Forge (modern library name).
    "technic-forge": [
        ("bin/version.json", '{"id":"1.12.2-forge","inheritsFrom":"1.12.2","libraries":[{"name":"net.minecraftforge:forge:1.12.2-14.23.5.2859"},{"name":"net.minecraft:launchwrapper:1.12"}]}'),
        ("config/forge.cfg", "general {\n}\n"),
        ("mods/example.jar", "not really a jar"),
    ],
    # bin/version.json, Fabric: every library is looked at.
    "technic-fabric": [
        ("bin/version.json", '{"inheritsFrom":"1.21.1","libraries":[{"name":"org.ow2.asm:asm:9.6"},{"name":"net.fabricmc:intermediary:1.21.1"},{"name":"net.fabricmc:fabric-loader:0.20.1"}]}'),
        ("options.txt", "lang:en_us\n"),
    ],
    # bin/version.json, vanilla with inheritsFrom.
    "technic-vanilla": [
        ("bin/version.json", '{"inheritsFrom":"1.21.4","libraries":[]}'),
        ("servers.dat", "\x0a\x00\x00\x00"),
    ],
    # bin/version.json, NeoForge: the version comes from the game arguments.
    "technic-neoforge": [
        ("bin/version.json", '{"inheritsFrom":"1.21.1","arguments":{"game":["--fml.neoFormVersion","20240808.144430","--fml.neoForgeVersion","21.1.268"]},"libraries":[{"name":"net.neoforged.fancymodloader:loader:4.0.39"}]}'),
    ],
    # bin/modpack.jar with a version.json and fmlversion.properties (no inheritsFrom).
    "technic-jar-json": [
        ("bin/modpack.jar", zip_bytes([
            ("version.json", '{"libraries":[{"name":"net.minecraftforge:minecraftforge:9.11.1.965"}]}'),
            ("fmlversion.properties", "fmlbuild.mcversion=1.6.4\nfmlbuild.major.number=6\n"),
        ])),
    ],
    # bin/modpack.jar without version.json: a local zip has no Minecraft version.
    "technic-jar": [
        ("bin/modpack.jar", zip_bytes([
            ("forgeversion.properties", "forge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n"),
            ("net/minecraft/client/Minecraft.class", "class"),
        ])),
        ("config/x.cfg", "x\n"),
    ],
}

out = Path(sys.argv[1]) / "input"
out.mkdir(parents=True, exist_ok=True)
for name, entries in CASES.items():
    (out / f"{name}.zip").write_bytes(zip_bytes(entries))
