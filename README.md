# Carmine

The UWP library of a Microsoft account on Linux: covers, download, launch and uninstall.
Everything goes through the `wine-uwp` command ([designgears/wine-uwp](https://github.com/designgears/wine-uwp)), which
Carmine installs if it is missing.

    ./build-appimage.sh   # dist/Carmine-x86_64.AppImage (needs docker and curl)
    ./install.sh          # copies it to ~/Applications and adds it to the menu
    cargo test            # needs cargo, clang, lld and llvm

The AppImage needs glibc 2.35 or newer (Debian 12, Ubuntu 22.04).

- **Installing wine-uwp** (`src/setup.rs`): its published build goes to `~/.local/opt/wine-uwp`, then its own scripts take the
  Windows files from Microsoft's free Windows 11 evaluation image (7 GB, or an x64 ISO you already have) and make the
  Wine prefix; DXVK and vkd3d-proton come last. An interrupted setup goes on from the last finished step. It needs 20 GB
  of free space and `7z`, `python3`, `curl`, `tar`, `xz` and `zstd`. The image Carmine downloaded is deleted afterwards.
  Log: `~/.local/share/wine-uwp/logs/carmine-setup.log`.
- **Library**: `src/helper.c` asks the account saved by wine-uwp (`winexboxauth.dll`), then the Microsoft Store's public
  catalogue describes the products. Cache: `~/.cache/carmine`.
- **More than 100 purchases**: wine-uwp only reads the first page. `patches/winexboxauth-library-paging.patch` reads them all.
- **Store**: the Microsoft Store's public lists and search. The lists only show UWP games for PC. A game is claimed or
  bought on its xbox.com page, in the browser; if xbox.com does not know it, the microsoft.com cart opens instead.
  Only games in the account's library can be downloaded.
- **Settings**: updates for Carmine, wine-uwp and DXVK/vkd3d-proton, and fresh prices. Carmine and wine-uwp downloads are
  checked against their published hash. The previous wine-uwp (`wine-uwp.previous`) and prefix (`prefix.before-update`)
  are kept, and put back if the new one does not work. While Carmine's repository is private, its updates go through `gh`.
- **Filters**: type (games by default), status, genre, compatibility and sorting, in a single Library tab.
- **Downloads**: always one at a time, from a waiting list that can be reordered and goes on at the next start. Pausing
  stops wine-uwp, which later resumes from the files already complete.
- **Per-game settings**: each game's `local.env` is copied to `~/.config/carmine/games` and put back after a
  reinstallation. Gears of War 4 gets the ones it needs automatically.
- **Formats**: UWP packages only (`appx`, `eappx`, `msix`, `emsix` and their bundles). MSIXVC games are listed as not
  compatible, and hidden by default.
- The interface is in English, or in French from the settings (`src/lang.rs`).
- `WINE_UWP` (command) and `WINE_UWP_DATA` (data) change the default locations.

## Repositories used

| Repository | Used for |
|---|---|
| [designgears/wine-uwp](https://github.com/designgears/wine-uwp) | Signs in, downloads, installs and runs the apps; `patches/` holds a change to it |
| [doitsujin/dxvk](https://github.com/doitsujin/dxvk) | Direct3D 11, installed by wine-uwp's script |
| [HansKristian-Work/vkd3d-proton](https://github.com/HansKristian-Work/vkd3d-proton) | Direct3D 12, installed by wine-uwp's script |
| [ValveSoftware/Proton](https://github.com/ValveSoftware/Proton) | Source of those two libraries when Proton Experimental is installed |
| [slint-ui/slint](https://github.com/slint-ui/slint) | Interface |
| [algesten/ureq](https://github.com/algesten/ureq) | HTTP requests |
| [serde-rs/serde](https://github.com/serde-rs/serde), [serde-rs/json](https://github.com/serde-rs/json) | JSON data |
| [rust-lang/libc](https://github.com/rust-lang/libc) | System calls |
| [PapillonApp/papicons](https://github.com/PapillonApp/papicons) | Icons, MIT licence (`ui/icons/LICENSE`) |
| [AppImage/appimagetool](https://github.com/AppImage/appimagetool), [AppImage/type2-runtime](https://github.com/AppImage/type2-runtime) | Building the AppImage |
| [domsvoboda/nexus-launcher](https://github.com/domsvoboda/nexus-launcher) | Reference for how purchases open in the browser; Carmine contains none of its code |

The other Rust libraries, pulled in by these, are listed in `Cargo.lock`.

Independent project, not affiliated with Microsoft or Xbox.
