<p align="center"><img src="packaging/icons/128.png" alt="" width="96"></p>
<h1 align="center">Carmine</h1>
<p align="center">Your Microsoft Store UWP games on Linux: browse, download and play, through <a href="https://github.com/designgears/wine-uwp">wine-uwp</a>.</p>
<p align="center">
<a href="../../releases/latest">Download</a> ·
<a href="#install">Install</a> ·
<a href="#games">Games</a> ·
<a href="docs/HOW-IT-WORKS.md">How it works</a> ·
<a href="CONTRIBUTING.md">Contribute</a>
</p>

![Carmine's library](docs/library.webp)

- **Library**: the UWP games and apps your Microsoft account owns, with filters and sorting.
- **Accounts**: add several Microsoft accounts, switch between them and sign out from the menu at the top right.
- **Downloads**: one at a time, from a waiting list you can reorder, with pause and resume.
- **Store**: lists, search, prices and deals. Purchases open in your browser.
- **Setup and updates**: installs wine-uwp for you, and keeps it up to date. The settings let you choose between the
  original [designgears/wine-uwp](https://github.com/designgears/wine-uwp) and [wine-fenix](https://github.com/oO0Loulou0Oo/wine-fenix), its fork, where more games work.
- In English and French.

| A game | The Store |
|---|---|
| ![Gears of War 4's page](docs/game.webp) | ![The Store page](docs/store.webp) |

## Install

1. Download `Carmine-x86_64.AppImage` from the [latest release](../../releases/latest).
2. Make it executable and start it:

       chmod +x Carmine-x86_64.AppImage
       ./Carmine-x86_64.AppImage

3. Let Carmine install wine-uwp, then sign in to your Microsoft account.

You need an x86_64 PC, glibc 2.35 or newer (Debian 12, Ubuntu 22.04) and a graphics card with Vulkan. Installing wine-uwp
takes 20 GB of free space, `7z`, `python3`, `curl`, `tar`, `xz` and `zstd`, and downloads Microsoft's free Windows 11
evaluation image (7 GB), unless you already have a Windows 11 x64 ISO.

## Games

This is a young project: many games will not work, and Microsoft refuses the licence of some. What has been tried so far,
on one PC (CachyOS, NVIDIA):

| Game | State |
|---|---|
| Gears of War 4 | Benchmark and campaign work, in full screen |
| Gears of War: Ultimate Edition | Only with the fork, v2026.12.29 or later: the campaign starts and plays (first level, shooting, saves, full screen from its Video options). Its online services do not connect: no multiplayer |
| Forza Motorsport 6: Apex | Races start and drive, in full screen too, but only with the fork of wine-uwp (Settings > wine-uwp source), and vkd3d-proton 3.0.1 (newer versions can freeze it at startup on NVIDIA). With the original: "unsupported graphics card" |
| Halo Wars 2 | Only with the fork: campaign, skirmish, saves and full screen work, about 97 fps at 1920x1200 Ultra on an RTX 4060 Laptop. Its online services do not connect: no multiplayer or challenges. Needs v2026.12.26 or later |
| Crackdown 3: Campaign | Only with the fork: starts and plays (new agent, first room, saves, sound, full screen), about 136 fps there at 1920x1200 on an RTX 4060 Laptop once the game's own 30 fps limit is raised. Shooting, fights and the open city (Keys to the City) work too. Coming back after a death there did not work in the one test made; driving and the rest of the campaign are untested. Needs v2026.12.26.1 or later |
| Crackdown 3: Wrecking Zone | Reaches its title only, even with the fork; it is online only |
| ReCore | Only with the fork: playable with mouse and keyboard, and the save is kept. Click in the window once before pressing Return on the title screen |
| Phantom Dust | Opens, signs in and reaches profile creation; matches not tried. Play in a window: full screen is broken |
| Phantom Dust with [Rebirth](https://github.com/SnowRyze/Phantom-Dust-Rebirth) | Same, and connects to Rebirth's online service; full screen works. Rebirth is installed separately |
| Microsoft Solitaire Collection | Playable, best with the fork: with the original it can close when a game is opened. No cloud saves (choose Cancel in its sync error) |
| Microsoft Mahjong | Playable as a guest; no cloud saves |
| Candy Crush Saga | Only with the fork: levels start and play |
| Secrets of the Vatican | Plays up to its first puzzle; fills the screen only with the fork. Not tried further |
| Four in a Row Connect+ | Only with the fork: playable |
| PACNINJA MAN & GHOSTS | Only with the fork: playable with the keyboard |
| Rabbit of Destiny (web app) | Only with the fork: playable, about 50 fps |
| Alien Shooter W (web app) | Only with the fork: reaches its first level, about 30 fps |

Tried another one? [Tell us how it went](../../issues/new?template=game.yml), good or bad.

**Not supported**: games in the MSIXVC format, which covers most recent PC Game Pass titles (Halo Infinite, for example).
They are not UWP apps.

Carmine only downloads what your account owns.

## Build

    ./build-appimage.sh   # dist/Carmine-x86_64.AppImage (needs docker and curl)
    ./install.sh          # copies it to ~/Applications and adds it to the menu
    cargo test            # needs cargo, clang, lld and llvm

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

## Licence

[GPL-3.0-or-later](LICENSE). The icons in `ui/icons` are under the MIT licence, and the change to wine-uwp in `patches/` is under
wine-uwp's own, LGPL-2.1-or-later.

Independent project, not affiliated with Microsoft or Xbox. Game names and artwork belong to their owners.
Developed with the help of an AI assistant (Claude Code).
