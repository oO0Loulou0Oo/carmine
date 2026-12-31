# Contributing

- **A game works, or does not?** Open a [game report](../../issues/new?template=game.yml). This is the most useful help.
  The [list of games](https://oo0loulou0oo.github.io/carmine/) is made from `docs/games.json`.
- **A problem in Carmine?** Open a [bug report](../../issues/new?template=bug.yml).
- **A game crashes once started?** It is most likely wine-uwp's: search [its issues](https://github.com/designgears/wine-uwp/issues) too.
- **Code**: read [how it works](docs/HOW-IT-WORKS.md), keep changes small, and run `cargo test`. Texts exist in English and
  French: `tr("en", "fr")` in Rust, `Lang.fr ? "fr" : "en"` in `ui/app.slint`.

Before you post a log, remove your name, e-mail address and gamertag from it. Never post tokens or a Windows ISO.
