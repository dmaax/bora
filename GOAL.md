# Project: Prism Launcher — Complete Rewrite in Rust

## 1. Objective

Perform a complete, production-grade rewrite of **Prism Launcher** using the Rust programming language.

The goal is to recreate the original application's entire functionality, architecture, workflows, and user experience while replacing its existing implementation with a modern, maintainable, efficient, and reliable Rust codebase.

This is NOT a simplified implementation, a prototype, an MVP, or a launcher inspired by Prism Launcher.

**Every feature available in the original Prism Launcher must be implemented and fully functional in the Rust rewrite.**

The original project is the functional specification and the ultimate reference for expected behavior.

Official repository:
https://github.com/PrismLauncher/PrismLauncher

Documentation:
https://prismlauncher.org/wiki/

## 2. Core Requirements

- Use Rust as the primary and exclusive application implementation language.
- Do not embed or wrap the original Prism Launcher executable.
- Do not use the original Qt/C++ implementation as a backend.
- Do not create a superficial UI that delegates functionality to external scripts.
- Preserve compatibility with existing Prism Launcher data and configurations.
- Preserve Minecraft instance compatibility.
- Preserve existing modding ecosystem integrations.
- Maintain cross-platform support.
- Prioritize performance, memory efficiency, reliability, and security.

The resulting application must be independently executable.

## 3. Feature Parity

Before implementing anything, thoroughly investigate the original Prism Launcher source code, documentation, and user-facing functionality.

Create a comprehensive feature inventory.

The following categories are mandatory.

### 3.1 Instance Management

Implement:

- Create Minecraft instances.
- Import existing instances.
- Clone instances.
- Rename instances.
- Delete instances.
- Export instances.
- Manage instance groups.
- Manage instance icons.
- Edit instance-specific settings.
- Manage instance notes and metadata.
- Instance screenshots and associated files.
- Instance-specific Java configurations.
- Instance-specific memory allocation.
- Instance-specific JVM arguments.
- Instance-specific environment variables.
- Instance-specific launch commands.
- Instance-specific window settings.
- Instance-specific game directories.
- Instance-specific mod loader configurations.

Instances must remain isolated and independently configurable.

### 3.2 Minecraft Version Management

Support:

- Vanilla Minecraft.
- Legacy Minecraft versions.
- Modern Minecraft versions.
- Snapshot releases.
- Historical versions.
- Custom Minecraft versions.
- Version manifests.
- Version metadata.
- Client downloads.
- Asset downloads.
- Library downloads.
- Native libraries.
- Version inheritance.
- Version dependency resolution.
- Download verification.
- Download resumption where supported.
- Offline operation when required files are available.

Implement proper version resolution and dependency management.

### 3.3 Mod Loader Support

Provide complete support for:

- Forge.
- NeoForge.
- Fabric.
- Quilt.
- Legacy Forge installations.
- LiteLoader, where compatible.
- Other loaders supported by the original application.

Implement loader installation, version discovery, compatibility checks, dependency resolution, and updates.

Do not assume all loaders use the same installation mechanism.

### 3.4 Mod Management

Implement:

- Mod installation.
- Mod removal.
- Mod activation and deactivation.
- Mod updates.
- Mod metadata.
- Mod compatibility information.
- Mod file management.
- Mod dependency information.
- Modpack integration.
- Mod filtering and searching.
- Mod version management.

Support popular mod distribution platforms, including:

- Modrinth.
- CurseForge.

Respect their respective APIs, authentication requirements, licensing conditions, and rate limits.

### 3.5 Resource Packs, Shader Packs and Data Packs

Implement complete management for:

- Resource packs.
- Shader packs.
- Data packs.
- Texture packs.
- Resource pack activation.
- Resource pack removal.
- Resource pack compatibility.
- Resource pack metadata.
- Resource pack installation from supported platforms.

### 3.6 Modpack Management

Support:

- Modrinth modpacks.
- CurseForge modpacks.
- Technic modpacks.
- ATLauncher-compatible imports.
- MultiMC-compatible imports.
- Prism Launcher-compatible imports.
- ZIP-based modpacks.
- Modrinth `.mrpack`.
- CurseForge manifest-based modpacks.

Implement:

- Modpack installation.
- Modpack updates.
- Modpack export.
- Modpack import.
- Dependency resolution.
- Overrides.
- Configuration preservation.
- Version migration.
- Modpack validation.

Ensure imported modpacks reproduce their expected original configuration.

### 3.7 Account Management and Authentication

Implement:

- Microsoft account authentication.
- Xbox Live authentication.
- XSTS authentication.
- Minecraft Services authentication.
- Minecraft ownership verification.
- Minecraft profile retrieval.
- Multiple account support.
- Account switching.
- Account removal.
- Token refresh.
- Authentication expiration handling.
- Secure credential storage.

Authentication must follow Microsoft's supported OAuth and Xbox authentication flows.

Never store plaintext credentials or tokens unnecessarily.

### 3.8 Java Management

Implement:

- Automatic Java detection.
- Java version discovery.
- Java runtime installation.
- Multiple Java installations.
- Java path configuration.
- Java compatibility validation.
- Minecraft version-specific Java requirements.
- JVM argument configuration.
- Memory allocation.
- Custom Java arguments.

Support different Java versions required by historical and modern Minecraft releases.

### 3.9 Downloads and Networking

Implement a robust asynchronous download subsystem.

Requirements:

- Concurrent downloads.
- Configurable download limits.
- Download progress.
- Download cancellation.
- Download retries.
- Timeout management.
- Checksum validation.
- Download caching.
- HTTP error handling.
- Proxy support.
- Network configuration.
- Mirror support where applicable.
- Download queue management.
- Resumable downloads where supported.

All download operations must be asynchronous and must not block the UI.

### 3.10 Minecraft Launching

Implement the complete Minecraft launch pipeline:

1. Validate the instance.
2. Resolve the Minecraft version.
3. Resolve the mod loader.
4. Validate Java compatibility.
5. Prepare libraries.
6. Prepare native libraries.
7. Prepare assets.
8. Resolve authentication.
9. Construct JVM arguments.
10. Construct Minecraft arguments.
11. Configure the working directory.
12. Launch the process.
13. Capture standard output and standard error.
14. Display logs.
15. Track process status.
16. Handle crashes and abnormal termination.

Support:

- Custom JVM arguments.
- Custom Minecraft arguments.
- Custom environment variables.
- Game resolution.
- Fullscreen mode.
- Native extraction.
- Logging configuration.
- Multiple simultaneously running instances.

### 3.11 Console and Logs

Implement:

- Live Minecraft console.
- Standard output streaming.
- Standard error streaming.
- Log filtering.
- Log searching.
- Copying logs.
- Saving logs.
- Crash detection.
- Crash reports.
- Process termination.
- Instance-specific logs.

### 3.12 Screenshots and Game Integration

Preserve functionality for:

- Screenshot management.
- Screenshot viewing.
- Opening Minecraft directories.
- Opening instance directories.
- Opening logs.
- Game process management.

### 3.13 Global Settings

Reimplement all global settings from the original application, including:

- Language.
- Theme.
- UI preferences.
- Java settings.
- Memory settings.
- Download settings.
- Proxy configuration.
- Account management.
- Launcher behavior.
- Update settings.
- Console settings.
- Environment settings.
- Custom paths.
- Integration settings.

### 3.14 Updates

Implement:

- Launcher update checks.
- Update notifications.
- Version information.
- Release channel selection, if supported.
- Safe update installation.
- Rollback-safe update procedures.

### 3.15 Migration and Compatibility

One of the most important requirements is compatibility with existing Prism Launcher installations.

The Rust application must be able to:

- Detect existing Prism Launcher installations.
- Read existing configuration files.
- Read existing accounts and account references where safely possible.
- Discover existing instances.
- Preserve instance metadata.
- Preserve Java configurations.
- Preserve custom JVM arguments.
- Preserve mod configurations.
- Preserve resource packs and shader packs.
- Preserve launcher settings.
- Preserve directory structures.

Do not modify or migrate the original installation destructively.

Provide a migration preview and backup mechanism.

## 4. Technology Stack

Use a modern Rust ecosystem.

Suggested technologies:

| Component | Suggested Technology |
|---|---|
| Language | Rust stable |
| Async runtime | Tokio |
| HTTP client | Reqwest |
| Serialization | Serde |
| Error handling | anyhow + thiserror |
| Logging | tracing |
| Database | SQLite, if needed |
| Archive handling | zip, tar, flate2 |
| Hashing | sha1, sha2 |
| Process management | tokio::process |
| Filesystem | tokio::fs |
| OAuth | oauth2 |
| UI | Tauri + TypeScript or another suitable native Rust UI framework |
| UI communication | Typed IPC |
| Testing | cargo test |
| Benchmarking | Criterion |

These are recommendations, not mandatory dependencies.

Evaluate the architecture before selecting the final stack.

Prefer native Rust libraries over unnecessary external dependencies.

The UI must remain responsive during downloads, instance operations, authentication, and Minecraft execution.

## 5. Architecture

Design the application as a modular system.

Suggested structure:

```text
launcher/
├── Cargo.toml
├── crates/
│   ├── core/
│   ├── minecraft/
│   ├── version_manager/
│   ├── instance_manager/
│   ├── mod_loader/
│   ├── mod_manager/
│   ├── modpack/
│   ├── authentication/
│   ├── java_manager/
│   ├── downloader/
│   ├── process_manager/
│   ├── logging/
│   ├── migration/
│   ├── platform_integrations/
│   └── ui/
├── frontend/
├── tests/
├── docs/
└── scripts/
```

This structure is illustrative.

Adjust it when necessary, but maintain clear separation of responsibilities.

### Architectural principles

- Modular design.
- Strong type safety.
- Explicit error handling.
- Dependency injection where appropriate.
- Asynchronous I/O.
- Minimal global state.
- Testable business logic.
- Platform abstraction.
- Well-defined public interfaces.
- Separation between UI and core functionality.

The Minecraft engine and launcher logic must not depend on the UI implementation.

## 6. User Interface

Recreate the essential Prism Launcher user experience.

The interface should be:

- Modern.
- Responsive.
- Lightweight.
- Accessible.
- Keyboard-friendly.
- Consistent.
- Easy to navigate.

Preserve familiar workflows and terminology.

Users migrating from Prism Launcher should not need to relearn the entire application.

Implement all relevant screens:

- Main instance view.
- Instance creation wizard.
- Instance configuration.
- Account manager.
- Java manager.
- Mod manager.
- Modpack browser.
- Resource pack manager.
- Settings.
- Download manager.
- Console.
- Logs.
- Update interface.

The UI must communicate with the Rust core through well-defined typed interfaces.

Never duplicate business logic in the frontend.

## 7. Security

Treat security as a first-class requirement.

Implement:

- Secure token storage.
- Safe archive extraction.
- Path traversal protection.
- Input validation.
- TLS verification.
- Dependency integrity verification.
- Safe temporary file handling.
- Process argument escaping.
- Secure update validation.
- Protection against malicious modpack archives.
- Least-privilege filesystem operations.

Never execute arbitrary commands from downloaded metadata.

Never disable TLS certificate validation.

## 8. Cross-Platform Support

The application must support:

- Linux.
- Windows.
- macOS.

Account for platform-specific:

- Filesystem paths.
- Java discovery.
- Native libraries.
- Process management.
- Credential storage.
- File permissions.
- Application packaging.
- Window management.

Do not implement Linux-only assumptions in the core.

## 9. Testing and Validation

A feature is not considered implemented simply because its interface exists.

Every feature must have appropriate tests.

Implement:

- Unit tests.
- Integration tests.
- End-to-end tests.
- Compatibility tests.
- Migration tests.
- Authentication tests.
- Download tests.
- Version resolution tests.
- Mod loader installation tests.
- Minecraft launch tests.

Create fixtures based on real Prism Launcher configurations and instances.

Where practical, compare the Rust implementation against the original application's behavior.

Use automated tests to validate:

- Vanilla installations.
- Forge installations.
- NeoForge installations.
- Fabric installations.
- Quilt installations.
- Modrinth modpacks.
- CurseForge modpacks.
- Legacy Minecraft versions.
- Existing Prism Launcher instances.

Tests must not require real Microsoft credentials in CI.

Use mocks and controlled test fixtures for authentication.

## 10. Development Methodology

Do not attempt to implement the entire application in one massive, unstructured code-generation operation.

Work incrementally.

### Phase 1 — Research and Reverse Engineering

- Inspect the entire original repository.
- Identify all user-facing features.
- Identify all configuration formats.
- Map all important workflows.
- Understand Minecraft version metadata.
- Understand mod loader installation mechanisms.
- Understand authentication flows.
- Document platform-specific behavior.
- Identify compatibility requirements.

Deliverable: `docs/FEATURE_PARITY.md`.

Every identified feature must have an implementation status.

### Phase 2 — Architecture

- Define the Rust workspace.
- Establish module boundaries.
- Define shared data models.
- Define error handling.
- Define asynchronous execution patterns.
- Define UI communication.
- Define persistence and configuration formats.

Deliverables:

- `docs/ARCHITECTURE.md`
- `docs/DATA_MODEL.md`
- Initial compilable workspace.

### Phase 3 — Core Implementation

Implement:

1. Filesystem and configuration handling.
2. Instance management.
3. Version metadata.
4. Download engine.
5. Java management.
6. Minecraft launch pipeline.
7. Process management.
8. Authentication.
9. Mod loader integrations.
10. Modpack management.
11. Remaining feature parity requirements.

### Phase 4 — User Interface

Implement the complete UI.

Connect every screen to real backend functionality.

Do not use placeholder buttons or simulated operations.

### Phase 5 — Compatibility

Test the application using actual Prism Launcher data.

Fix migration, configuration, version resolution, and instance compatibility issues.

### Phase 6 — Production Readiness

Implement:

- Crash handling.
- Logging.
- Performance optimization.
- Security validation.
- Application packaging.
- Update infrastructure.
- CI/CD.
- Documentation.

### Phase 7 — Feature Parity Audit

Compare the finished application against `docs/FEATURE_PARITY.md`.

Every feature must be marked as one of:

- Implemented and tested.
- Implemented but insufficiently tested.
- Partially implemented.
- Not implemented.

The project is NOT complete while any mandatory feature remains partially implemented or unimplemented.

## 11. Engineering Rules

Follow these rules throughout development:

1. Never silently remove functionality.
2. Never replace real implementations with placeholders.
3. Never fake successful operations.
4. Never ignore errors that could compromise instance integrity.
5. Never overwrite user data without explicit confirmation or a safe backup.
6. Never assume that a feature is unnecessary because it is rarely used.
7. Never introduce unnecessary breaking changes.
8. Never hardcode external API credentials.
9. Never block the UI thread.
10. Never sacrifice compatibility for architectural convenience.
11. Avoid unnecessary abstractions and overengineering.
12. Follow Rust idioms and ownership principles.
13. Keep dependencies updated and audited.
14. Document important architectural decisions.
15. Ensure that every implemented feature is actually usable.

When encountering unclear behavior, inspect the original implementation instead of guessing.

## 12. Progress Tracking

Maintain a persistent development checklist in:

`docs/IMPLEMENTATION_STATUS.md`

For each feature, document:

- Feature name.
- Original Prism Launcher behavior.
- Rust implementation status.
- Relevant modules.
- Tests.
- Known limitations.
- Remaining work.

Update this document after every meaningful development milestone.

Maintain a `docs/DECISIONS.md` file documenting important architectural and compatibility decisions.

## 13. Definition of Done

The project is considered complete only when:

- All original user-facing features are implemented.
- All supported Minecraft versions work.
- All supported mod loaders work.
- All supported modpack formats work.
- Microsoft authentication works.
- Existing Prism Launcher instances can be migrated or opened.
- Existing configurations are preserved.
- Downloads are reliable.
- Minecraft processes launch and terminate correctly.
- Console and logs work.
- All settings are functional.
- Cross-platform support is validated.
- Security requirements are satisfied.
- Automated tests pass.
- No critical feature depends on the original C++ application.
- No mandatory feature is represented by a placeholder.

## 14. First Assignment

Start by researching the original Prism Launcher repository.

Do not immediately start writing the application.

Your first tasks are:

1. Inspect the original repository structure.
2. Read its documentation.
3. Inventory all user-facing features.
4. Identify the original configuration formats.
5. Map the major application workflows.
6. Identify external APIs and integrations.
7. Determine compatibility requirements.
8. Produce a detailed implementation plan.

Create `docs/FEATURE_PARITY.md` and `docs/ARCHITECTURE.md`.

Then establish the initial Rust workspace and begin implementing the project incrementally.

**Important: This is a complete software replacement project. Optimize for correctness, compatibility, feature completeness, and long-term maintainability rather than implementation speed.**
