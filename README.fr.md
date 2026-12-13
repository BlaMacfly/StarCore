<p align="center">
  <img src="assets/StarCore.png" alt="StarCore" width="360">
</p>

<p align="center">
  <b>Un cœur d'émulateur de serveur WildStar, écrit en Rust.</b><br>
  <a href="README.md">English version</a>
</p>

---

StarCore est une réécriture en Rust du cœur de [NexusForever](https://github.com/NexusForever/NexusForever),
l'émulateur de serveur WildStar écrit en C#. Il vise le client **WildStar 1.7.8.16042** et conserve **tel quel le schéma
MariaDB** de NexusForever : une installation existante (comptes, personnages) continue de fonctionner, et les deux
serveurs peuvent se relayer sur les mêmes données.

> **État : début du développement.** La cryptographie est portée et vérifiée octet par octet contre NexusForever ; les
> serveurs de connexion (STS et Auth) sont le premier jalon. StarCore ne fait pas encore tourner le monde du jeu :
> utilisez NexusForever pour cela.

## Objectifs

- **Un seul exécutable**, un seul fichier de configuration, pas de courtier de messages : STS, Auth et Monde sont des
  modules d'un unique processus `starcore` (chacun peut être désactivé, par exemple pour tourner à côté des services de
  NexusForever).
- **Compatible avec les données de NexusForever** : mêmes bases, même format de compte, mêmes données de jeu extraites
  (`.tbl`, `.bin`, `.nfmap`).
- **Protocole exact au bit près** : chaque primitive et chaque paquet sont vérifiés contre des sorties enregistrées
  depuis les assemblages compilés de NexusForever (voir [`tools/reference-vectors`](tools/reference-vectors)).
- **Messages du serveur traduits** : anglais d'abord, puis français, allemand et chinois, selon la langue du client.

Le plan, phase par phase, est dans [`docs/roadmap.md`](docs/roadmap.md) ; l'étude de NexusForever sur laquelle il
s'appuie est dans [`docs/architecture-analysis.md`](docs/architecture-analysis.md) (documents en anglais, langue
principale du projet).

## Organisation

| Chemin | Contenu |
|---|---|
| `crates/starcore-crypto` | SRP6 (côtés serveur et client), RC4, PacketCrypt |
| `crates/starcore-protocol` | flux de bits, trames, opcodes, messages |
| `crates/…` | les autres crates arrivent phase par phase (base de données, STS, Auth, Monde…) |
| `tools/reference-vectors` | programme C# qui enregistre les sorties exactes de NexusForever |
| `vectors/` | les vecteurs de référence enregistrés |
| `docs/` | analyse, feuille de route, notes sur le protocole et les tests |

## Compilation

Nécessite une chaîne Rust stable récente (édition 2024).

```powershell
cargo build --release
cargo test
```

## Données du jeu

StarCore a besoin de données extraites d'un client WildStar que vous possédez (tables de jeu, cartes), produites par le
MapGenerator de NexusForever. **Ces données ne sont jamais distribuées avec StarCore** et ne doivent jamais être
ajoutées à ce dépôt.

## Licence et remerciements

StarCore est un portage de NexusForever : c'en est donc une œuvre dérivée, distribuée sous la même licence, la
**GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE), SPDX `AGPL-3.0-only`). En résumé : vous pouvez
l'utiliser, le modifier et le partager, mais toute version modifiée que vous distribuez, **ou que vous mettez à la
disposition de joueurs par le réseau**, doit être accompagnée de son code source, sous la même licence.

L'essentiel de ce que StarCore sait du protocole et du jeu WildStar vient du projet NexusForever et de ses
contributeurs ; qu'ils en soient remerciés.

WildStar est une marque de NCSOFT Corporation. StarCore est un projet de fans, sans lien avec NCSOFT ni Carbine Studios
et non approuvé par eux.
