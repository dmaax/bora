# In-JVM launch helper (vendored)

`java/launcher/` and `java/javacheck/` are copied unchanged from Prism Launcher
12.0.0 (`libraries/launcher`, `libraries/javacheck`, commit `9e44e92`), GPL-3.0 —
see `java/launcher/LICENSE`. `JavaCheck.jar` prints `os.arch`, `java.version` and
`java.vendor`; using it keeps the stored Java facts identical to Prism's.

Decision D-005: the helper runs *inside* the game JVM, so it stays Java. Keeping
Prism's exact code keeps the launch-script protocol (`org.prismlauncher.EntryPoint`
reads the script from stdin) and the legacy applet / online-fix behaviour identical.

Build with `java/build.sh` (needs Docker, uses `eclipse-temurin:8-jdk`): produces
`target/java/NewLaunch.jar`, `NewLaunchLegacy.jar` and `JavaCheck.jar` as Java 7
bytecode. Source lists mirror Prism's `libraries/launcher/CMakeLists.txt`.
