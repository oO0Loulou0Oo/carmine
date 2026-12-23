# Carmine

La bibliothèque UWP d'un compte Microsoft sous Linux : jaquettes, téléchargement, lancement, désinstallation.
Tout passe par la commande `wine-uwp` ([designgears/wine-uwp](https://github.com/designgears/wine-uwp)), déjà configurée.

    ./build-appimage.sh   # dist/Carmine-x86_64.AppImage (docker et curl)
    ./install.sh          # la copie dans ~/Applications et l'ajoute au menu
    cargo test            # cargo, clang, lld et llvm sont nécessaires

L'AppImage ne contient pas wine-uwp : il doit déjà être installé. Elle demande glibc 2.35 ou plus récent
(Debian 12, Ubuntu 22.04).

- **Bibliothèque** : `src/helper.c` interroge le compte enregistré par wine-uwp (`winexboxauth.dll`), puis le catalogue
  public du Microsoft Store décrit les produits. Cache : `~/.cache/carmine`.
- **Plus de 100 achats** : wine-uwp ne lit que la première page. `patches/winexboxauth-library-paging.patch` lit tout.
- **Magasin** : listes et recherche publiques du Microsoft Store. Les rayons ne montrent que les jeux UWP pour PC. Comme
  avec Nexus Launcher, un jeu s'obtient ou s'achète sur sa page xbox.com, dans le navigateur ; si xbox.com ne le connaît
  pas, c'est le panier de microsoft.com qui s'ouvre.
  Seuls les jeux de la bibliothèque du compte se téléchargent.
- **Paramètres** : mises à jour de Carmine, de wine-uwp, de DXVK/vkd3d-proton et de Xodus, vérifiées par empreinte, et actualisation
  des prix. L'ancien wine-uwp (`wine-uwp.previous`) et l'ancien préfixe (`prefix.before-update`) sont gardés, et remis
  si le nouveau ne fonctionne pas. Tant que le dépôt de Carmine est privé, ses mises à jour passent par `gh`.
  Le backend et les runtimes de Xodus sont mis à jour par le moteur de Nexus Launcher (`--rust-core`), Nexus étant fermé.
- **Filtres** : type (jeux par défaut), état, genre, moteur et tri, dans un seul onglet Bibliothèque.
- **Téléchargements** : toujours un à la fois, dans une liste d'attente qu'on peut réordonner et qui reprend au prochain
  démarrage. La pause arrête wine-uwp, qui reprend ensuite aux fichiers déjà complets.
- **Réglages par jeu** : le `local.env` de chaque jeu est copié dans `~/.config/carmine/games` et remis après une
  réinstallation. Gears of War 4 reçoit d'office ceux dont il a besoin.
- Les jeux MSIXVC passent par Xodus : Carmine ouvre leur page dans Nexus Launcher pour les installer, puis les lance. Les
  options `--open-product` et `--launch-game` de Nexus s'en chargent. Carmine ne télécharge pas pendant que Nexus télécharge.
- L'interface est en anglais, ou en français au choix dans les paramètres (`src/lang.rs`).
- `WINE_UWP` (commande) et `WINE_UWP_DATA` (données) changent les emplacements par défaut.

Projet indépendant, sans lien avec Microsoft ni Xbox. Interface faite avec [Slint](https://slint.dev).
Icônes : [Papicons](https://github.com/PapillonApp/papicons), licence MIT (`ui/icons/LICENSE`).
