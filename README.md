# Stardew Mod Manager

A mod manager for Stardew Valley on Windows, written in Rust with Slint. It installs mods from GitHub releases in one click, and sends you to Nexus Mods for the rest: the app installs the file once it is in your Downloads folder, or when you drop it on the window. It can also make Steam's Play button open the game with mods.

Not affiliated with ConcernedApe, SMAPI or Nexus Mods.

While the app is open, your Discord profile shows what you are doing in it and how many mods are on. Settings > Preferences turns that off.

## Build

```
cargo run --release -p stardew-mod-manager
```

The interface has its rules in [DESIGN.md](DESIGN.md).

To publish a release, change `version` in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows, commit, then push a `v<version>` tag.

## Mod index

`index/index.json` is built from the SMAPI compatibility list and GitHub releases:

```
GITHUB_TOKEN=$(gh auth token) cargo run --release -p hub-core --bin indexer -- --out index/index.json
```

## Credits and licences

- Mod compatibility data: the [SMAPI compatibility list](https://github.com/Pathoschild/SmapiCompatibilityList) by Pathoschild ([MIT](https://github.com/Pathoschild/SmapiCompatibilityList/blob/HEAD/LICENSE)) and the [Stardew Valley Wiki](https://stardewvalleywiki.com/Modding:Mod_compatibility) contributors ([CC BY-NC-SA 3.0](https://creativecommons.org/licenses/by-nc-sa/3.0/)).
- Versions SMAPI refuses to load come from [SMAPI's metadata](https://github.com/Pathoschild/SMAPI/blob/HEAD/src/SMAPI.Web/wwwroot/SMAPI.metadata.json) by Pathoschild.
- Fonts: [Pixelify Sans](https://github.com/eifetx/Pixelify-Sans) and [Jersey 20](https://github.com/scfried/soft-type-jersey) (OFL 1.1).
- Art: [Honeyfield](https://lowbitlab-pixelart.itch.io/free-cozy-farm-pixel-starter-honeyfield) by Lowbit Lab Pixel (CC0 1.0). No game assets are included. With the game installed, the app reads its textures and sounds from your own copy.

The code is under the [MIT licence](LICENSE).
