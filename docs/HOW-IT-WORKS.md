# How Carmine works

Everything goes through the `wine-uwp` command ([designgears/wine-uwp](https://github.com/designgears/wine-uwp)).

- **Installing wine-uwp** (`src/setup.rs`): its published build goes to `~/.local/opt/wine-uwp`, then its own scripts take the
  Windows files from Microsoft's free Windows 11 evaluation image (7 GB, or an x64 ISO you already have) and make the
  Wine prefix; DXVK and vkd3d-proton come last. An interrupted setup goes on from the last finished step. It needs 20 GB
  of free space and `7z`, `python3`, `curl`, `tar`, `xz` and `zstd`. The image Carmine downloaded is deleted afterwards.
  Log: `~/.local/share/wine-uwp/logs/carmine-setup.log`.
- **Library**: `src/helper.c` asks the account saved by wine-uwp (`winexboxauth.dll`), then the Microsoft Store's public
  catalogue describes the products. Cache: `~/.cache/carmine`.
- **Accounts**: wine-uwp knows one account at a time, in `xboxauth.bin` in its prefix. Carmine keeps a copy per account in
  `~/.local/share/carmine/accounts` (still encrypted by wine-uwp, readable by your user only) and puts back the one you
  choose, after stopping Wine. That is why games and downloads must be closed first. An account being added that does not
  sign in gives way to the one before. Signing out deletes the account's copy, and the one in `prefix.before-update`.
  Installed games stay, but a game may refuse to start with an account that does not own it.
- **More than 100 purchases**: wine-uwp only reads the first page. `patches/winexboxauth-library-paging.patch` reads them all.
- **Store**: the Microsoft Store's public lists and search. The lists only show UWP games for PC. A game is claimed or
  bought on its xbox.com page, in the browser; if xbox.com does not know it, the microsoft.com cart opens instead.
  Only games in the account's library can be downloaded.
- **Settings**: updates for Carmine, wine-uwp and DXVK/vkd3d-proton, and fresh prices. Carmine and wine-uwp downloads are
  checked against their published hash. The previous wine-uwp (`wine-uwp.previous`) and prefix (`prefix.before-update`)
  are kept, and put back if the new one does not work. If Carmine's repository is private, its updates go through `gh`.
- **Filters**: type (games by default), status, genre, compatibility and sorting, in a single Library tab.
- **Downloads**: always one at a time, from a waiting list that can be reordered and goes on at the next start. Pausing
  stops wine-uwp, which later resumes from the files already complete.
- **Per-game settings**: each game's `local.env` is copied to `~/.config/carmine/games` and put back after a
  reinstallation. Gears of War 4 gets the ones it needs automatically.
- **Formats**: UWP packages only (`appx`, `eappx`, `msix`, `emsix` and their bundles). MSIXVC games are listed as not
  compatible, and hidden by default.
- The interface is in English, or in French from the settings (`src/lang.rs`).
- `WINE_UWP` (command) and `WINE_UWP_DATA` (data) change the default locations.
