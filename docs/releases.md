# Releases, update check, app icon

> Part of the project docs; the rules in `AGENTS.md` (keep current and compact, decided = user decisions, unverified flags) apply here too.

- **Releases** (`.github/workflows/release.yml`): push tag `vX.Y.Z` after
  bumping `Cargo.toml` `version`. The workflow fails on a mismatch (the
  update check would be wrong otherwise).
  - Windows: zipped `.exe`, `windows` subsystem (no console), unsigned.
  - macOS: zipped universal `.app` (`packaging/macos/Info.plist`, bundle
    id `com.github.tortlewortle.bitcraft-tracker`; a bundle so
    notifications come from our app). Ad-hoc signed, so Gatekeeper asks
    on the first launch.
  - Linux: `.tar.gz` built on ubuntu-22.04 (older glibc).
  - **Nightly**: daily at 03:00 UTC, or by manual run. It replaces the
    single `nightly` pre-release and skips when the tag is already at
    HEAD.
  - Files are named `bitcraft-tracker-nightly-<yyyymmdd>-<sha7>-<platform>`.
  - The update check uses `releases/latest`, which excludes
    pre-releases.
  - Repository: `TortleWortle/BitCraftBar`.
- **Update check** (`net::check_updates`): at startup and every 12h
  against the GitHub latest release (`core::version::is_newer`).
  - It shows *Update available* + Download (opens the release page) in
    the popup and the main window sidebar, with no notification.
  - *Check for updates* (`Command::CheckUpdates` →
    `Outgoing::UpdateChecked`) shows "Checking…" / "Up to date" /
    "Couldn't check".
  - No self-update: replacing a running `.exe` / `.app` has edge cases.
    Errors are silent (logged with `BITCRAFT_DEBUG`).
- **App icon** (`packaging/logo.png`): `packaging/make_icons.sh` (macOS)
  generates the committed `AppIcon.icns` and `app.ico`; rerun it after
  changing the logo.
  - macOS: the logo sits on a dark rounded square (`MAC_BG`): since macOS
    26, a non-rounded-square icon is shrunk onto a gray tile.
  - Windows: `build.rs` embeds the `.ico` as resource **1** (the id
    GPUI's window class loads); only built by CI.
  - Linux: no icon. The tray icon is drawn separately.
