"""Builds two FTB App instance folders (tiny, synthetic) in <out>/input/ftb and
points Prism's FTBAppInstancesPath at them."""
import struct, sys, zlib
from pathlib import Path

def png(w, h, rgba):
    raw = b"".join(b"\x00" + bytes(rgba) * w for _ in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")

out = Path(sys.argv[1])
ftb = out / "input" / "ftb"
# NeoForge from modLoader, JVM arguments, play time, a .ftbapp/logo (type 0 = PNG).
a = ftb / "a1b2c3"
(a / ".ftbapp").mkdir(parents=True)
(a / "instance.json").write_text('{"uuid":"a1b2c3","id":125,"versionId":12345,"name":"FTB Synthetic Neo","version":"1.4.0","mcVersion":"1.21.1","jvmArgs":"-Xss4M -Dfoo=bar","totalPlayTime":3725000,"modLoader":"neoforge-21.1.268","memory":4096,"extra":true}')
(a / ".ftbapp" / "logo").write_bytes(b"\x00" + png(8, 8, (200, 30, 30, 255)))
(a / "mods").mkdir()
(a / "mods" / "a.jar").write_text("jar")
(a / "options.txt").write_text("lang:en_us\n")
# No modLoader value: the loader comes from .ftbapp/version.json; no JVM arguments, no picture.
b = ftb / "d4e5f6"
(b / ".ftbapp").mkdir(parents=True)
(b / "instance.json").write_text('{"uuid":"d4e5f6","id":7,"versionId":99,"name":"FTB Synthetic Fabric","version":"2.0","mcVersion":"1.21.1","jvmArgs":"","totalPlayTime":0,"modLoader":""}')
(b / ".ftbapp" / "version.json").write_text('{"targets":[{"name":"minecraft","version":"1.21.1","type":"game"},{"name":"fabric","version":"0.20.1","type":"modloader"}]}')
(b / "config").mkdir()
(b / "config" / "c.toml").write_text("x = 1\n")
cfg = out / "data" / "prismlauncher.cfg"
cfg.write_text(cfg.read_text() + "FTBAppInstancesPath=/work/input/ftb\n")
