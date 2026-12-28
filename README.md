<p align="center">
  <img src="crates/app/ui/icon.png" width="128" alt="">
</p>

<h1 align="center">Stardew Mod Manager</h1>

<p align="center">
  Find, install and update Stardew Valley mods in an app that looks like the game.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-833604" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/Rust%20%2B%20Slint-fa9305" alt="Made with Rust and Slint">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2f5d12" alt="MIT license"></a>
</p>

<p align="center">
  <img src="docs/explore.png" width="820" alt="The Explore page: categories on the left and a list of mods, each with a button to install it">
</p>

<p align="center">
  <a href="https://github.com/pendiego/Stardew-Mod-Manager/releases/latest"><b>Download the latest release</b></a>
</p>

## What it does

- **Installs in one click** the mods that have a GitHub release, along with the mods they need.
- **Helps with Nexus Mods.** It opens the mod's page and installs the file as soon as it reaches your Downloads folder. You can also drop zip, 7z and rar files on the window.
- **Updates your mods and SMAPI.** An update keeps the mod's settings, and you can undo it.
- **Turns mods off without deleting them**, and shows what is wrong with the others, such as a missing mod or an old XNB mod.
- **Sets up the game.** It finds your copy, installs SMAPI and makes Steam's Play button open the game with mods.
- **Speaks English and Portuguese.**
- **Has its own pixel art and sound effects**, so it looks the same with or without the game. You can turn the sounds off.

<table>
  <tr>
    <td width="50%"><img src="docs/installed.png" alt="The Installed page: one mod misses two others and has a button to install them"></td>
    <td width="50%"><img src="docs/drop.png" alt="A file held over the window, with the notice: Drop it here and I'll install it"></td>
  </tr>
  <tr>
    <td align="center">See what is missing and install it</td>
    <td align="center">Drop a file you downloaded</td>
  </tr>
</table>

The pictures show sample data.

## Install

<p align="center">
  <img src="docs/installer.png" width="480" alt="The setup window, with a choice to add a shortcut to the desktop and the Install button">
</p>

[Each release](https://github.com/pendiego/Stardew-Mod-Manager/releases/latest) has two files to download:

- **`Stardew-Mod-Manager-Setup.exe`** installs the app for your user, without asking for administrator permission. To remove it, use **Settings > Apps** in Windows. Your mods and SMAPI stay in the game.
- **`stardew-mod-manager.exe`** runs from any folder without installing.

The app updates itself either way.

## First steps

1. Open the app and pick your copy of Stardew Valley. It must be version 1.6.14 or newer.
2. Let the app install SMAPI, which loads the mods.
3. Find a mod in **Explore**:
   - **Install** downloads and installs it.
   - **On Nexus** opens its page. Log in, click **Manual download**, then **Slow download**.
4. Click **Play**.

## What it sends and keeps

The app has no account and no analytics.

| Where | What for |
|---|---|
| Nexus Mods | Searches, mod pages and pictures |
| GitHub | Mods, SMAPI, the list of mods and new versions of the app |
| smapi.io | Finding updates. It gets the IDs, versions and update keys of your mods, and your SMAPI and game versions |
| Discord, on your PC | Your profile shows what you are doing in the app and how many mods are on. **Settings > Preferences** turns this off |

| Folder | What is in it |
|---|---|
| `%LOCALAPPDATA%\Programs\StardewModManager` | The app, when installed |
| `%APPDATA%\StardewModManager` | Settings |
| `%LOCALAPPDATA%\StardewModManager` | Cache |
| `Mods\.stardew-mod-manager`, in the game's folder | Backups of updated and removed mods |

## Build

You need [Rust](https://rustup.rs) and the C++ tools from [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/).

```
cargo run --release -p stardew-mod-manager
```

To try the setup, copy the program to a name with `setup` in it and open the copy.

## Development

Run `cargo test --workspace` before a commit. The interface has its rules in [DESIGN.md](DESIGN.md).

**README pictures.** When a change shows in the app, update this file and render its pictures again. `<page>` is `explore`, `installed`, `drop` or `installer`, which needs `--size 760x520`:

```
cargo run --profile dev-fast -p stardew-mod-manager --example snapshot -- <page> docs/<page>.png --scenes --size 1024x700 --scale 1.5
```

**Art.** The sprites are the `.aseprite` files in `crates/app/art`. After changing one, write `crates/app/ui/art` again with [Aseprite](https://www.aseprite.org):

```
Aseprite --batch --script-param app=crates/app --script crates/app/art/export.lua
```

**Mod index.** `index/index.json` is built from the SMAPI compatibility list and GitHub releases:

```
GITHUB_TOKEN=$(gh auth token) cargo run --release -p hub-core --bin indexer -- --out index/index.json
```

**Release.** Change `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, and write the changes in `docs/releases/v<version>.md` under `### Added`, `### Changed` and `### Fixed`. Commit, then push a `v<version>` tag.

## Credits and licences

- [SMAPI](https://smapi.io) by Pathoschild loads the mods. The app downloads it from its own releases, and reads the versions it refuses to load from [its metadata](https://github.com/Pathoschild/SMAPI/blob/HEAD/src/SMAPI.Web/wwwroot/SMAPI.metadata.json).
- Mod compatibility data: the [SMAPI compatibility list](https://github.com/Pathoschild/SmapiCompatibilityList) by Pathoschild ([MIT](https://github.com/Pathoschild/SmapiCompatibilityList/blob/HEAD/LICENSE)) and the [Stardew Valley Wiki](https://stardewvalleywiki.com/Modding:Mod_compatibility) contributors ([CC BY-NC-SA 3.0](https://creativecommons.org/licenses/by-nc-sa/3.0/)).
- Art and sounds: made for this app. The sprites are in [crates/app/art](crates/app/art). No game assets are included.
- Fonts: [Pixelify Sans](https://github.com/eifetx/Pixelify-Sans) and [Jersey 20](https://github.com/scfried/soft-type-jersey) (OFL 1.1).
- Interface: [Slint](https://slint.dev).

The code is under the [MIT licence](LICENSE).

Stardew Valley belongs to ConcernedApe. This is a fan project, not affiliated with ConcernedApe, SMAPI or Nexus Mods.
