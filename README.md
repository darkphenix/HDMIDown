# HDMIDown — copier un fichier par un câble HDMI

**22,5 Mo/s d'un PC Windows vers un Mac, sans réseau ni clé USB.** Le PC affiche le
fichier sous forme d'images ; une carte de capture HDMI → USB les filme ; le Mac les
relit, corrige les erreurs et vérifie le fichier à l'octet près (SHA-256).

[![Aperçu de la vidéo de démonstration](demo/apercu.jpg)](demo/hdmidown-insta.mp4)

▶ [Vidéo de démonstration](demo/hdmidown-insta.mp4) (22 s, format vertical) : un vrai
transfert de 210 Mo en 9,3 s.

*In English: HDMIDown moves a file from a Windows PC to a Mac through an HDMI cable
and a cheap USB 2.0 capture card, at 22.5 MB/s. The PC renders the file as coloured
frames (WebGL2), the Mac captures them uncompressed, demodulates them (Rust),
corrects errors with Reed-Solomon and checks the SHA-256. Docs are in French.*

> Projet expérimental, mis au point sur un seul montage (un portable Windows, une carte
> UGREEN 25854, un Mac). Les réglages (niveaux, filtre de la carte, phase…) ont été
> mesurés sur ce matériel : une autre carte demandera de refaire les mesures.

## Sommaire

- [Comment ça marche](#comment-ça-marche)
- [Résultats](#résultats)
- [Matériel et installation](#matériel-et-installation)
- [Utilisation](#utilisation)
- [Ce qui limite le débit](#ce-qui-limite-le-débit)
- [Ce que la carte fait à l'image (mesures)](#ce-que-la-carte-fait-à-limage-mesures)
- [Format des images](#format-des-images)
- [Renvois, phase et canal retour](#renvois-phase-et-canal-retour)
- [Démonstrateur et vidéo](#démonstrateur-et-vidéo)
- [Pistes essayées sans gain](#pistes-essayées-sans-gain)
- [Fichiers](#fichiers)

## Comment ça marche

```
PC A (Windows)                                         Mac
fichier ─▶ Edge plein écran ──HDMI──▶ carte de capture ──USB 2──▶ HDMI Capture.app ─▶ keeper ─▶ hdmirecv ─▶ fichier
             ▲  (send.html, WebGL2)        (UGREEN 25854)            (images brutes)              (Rust)        │
             └───────────── cmd.json : paquets manquants, phase ◀── canal texte (CPC, USB) ◀─────────────────┘
```

1. **Émetteur** (PC A, `sender/`) : une page web en plein écran sur l'écran HDMI
   (Edge en kiosque, servie en local). Le fichier est découpé en paquets protégés
   par Reed-Solomon (6 Web Workers) ; le GPU (WebGL2) dessine chaque image : 45
   paquets, soit 2,25 Mo de données. Chaque paire de pixels porte 18 bits : la
   luminance de chaque pixel sur 32 niveaux, plus la couleur (Cb, Cr) sur 16 niveaux.
   Une nouvelle image toutes les 100 ms.
2. **Capture** (Mac, `capture/`, `tools/keeper.py`) : la carte livre du 1080p **non
   compressé** à 10 images/s (`yuvs`, 4:2:2) ; une petite appli Swift (AVFoundation)
   envoie les images brutes au « keeper », qui garde la carte ouverte et les diffuse
   en TCP.
3. **Récepteur** (Mac, `recv/`, Rust) : pour chaque bande de l'image (un paquet), il
   recale gain et décalage sur un préambule connu, défait le filtre de netteté de la
   carte, décide les symboles, corrige avec Reed-Solomon, vérifie le CRC, écrit le
   paquet à sa place dans le fichier. À la fin : SHA-256 comparé à celui du PC A.
4. **Canal retour** : le récepteur écrit dans `cmd.json`, sur le PC A, les paquets
   à renvoyer (et d'autres consignes, voir plus bas) ; l'émetteur relit ce fichier
   toutes les 100 ms. Ici ce canal passe par **CPC**, un autre projet (non inclus) :
   un ESP32-S3 branché en USB sur le PC A qui fournit un canal texte vers un petit
   agent PowerShell. `hdmidown` ne s'en sert que par deux opérations, « exécuter une
   commande PowerShell » et « écrire un fichier » (fonction `agent()`) : n'importe
   quel autre moyen de les faire (SSH, partage…) conviendrait.

## Résultats

**22,55 Mo/s soutenus** (profil `paire`, par défaut) : 200 Mo en 9,3 s, SHA-256
identique, en un seul passage. Erreurs avant correction : 57 ppm des symboles de
luminance, 156 ppm des décisions de couleur, toutes corrigées par Reed-Solomon
(~41 000 octets réparés sur 210 Mo). Reproduit sur une trentaine de transferts,
dont un fichier à 80 % de zéros et un fichier de 33 octets.

| Réglage (mesuré sur le matériel) | Débit |
|---|---|
| MJPEG 60 i/s, noir/blanc (1 bit/pixel) : la carte retombe à 30 i/s | 5,3 Mo/s |
| Brut 10 i/s, 16 niveaux de gris (4 bits/px), filtre compensé au récepteur | 8,3 Mo/s |
| Brut, **32 niveaux (5 bits/px) précompensés à l'émission**, RS 229/253 | 9,9 Mo/s |
| idem, RS 245/253, une image toutes les 100 ms : profil `brut` | 12,5 Mo/s |
| Couleur : Y 16 niveaux (70–185) + Cb et Cr 16 niveaux par paire, RS 246/254 : profil `couleur` | 20,0 Mo/s |
| Paire : 17 bits par paire, Y 23 niveaux (45–210), chroma recentrée selon Y : profil `paire17` | 21,2 Mo/s |
| **Paire : 18 bits par paire, Y 32 niveaux (30–225)**, chroma recentrée selon Y : profil `paire` | **22,6 Mo/s** |

Dessin des images par le GPU du PC A : **19 ms** par image au lieu de 71 ms sur le
CPU (6 Web Workers), mêmes erreurs, même débit (le plafond est la carte).

**Arrondi intelligent** (`smart`, par défaut en mode paire) : l'émetteur doit arrondir
R, G, B à l'entier ; au lieu d'arrondir chacun au plus près, il choisit parmi les 8
combinaisons voisines celle qui écarte le moins Y, Cb et Cr de leur cible (écarts
rapportés à la demi-distance entre niveaux, chroma pondérée par `smartw`). Sur 200 Mo :

| Arrondi | Y faux | Chroma faux |
|---|---|---|
| au plus près | 52 ppm | 180 ppm |
| intelligent, smartw = 1 | 32 ppm | 255 ppm |
| **intelligent, smartw = 3** | 58 ppm | **156 ppm** (−8 % au total) |
| intelligent, smartw = 6 | 80 ppm | 164 ppm |

## Matériel et installation

| Élément | Ici |
|---|---|
| PC A (émetteur) | portable Windows (i7-6700HQ, GTX 1070), Edge, Python 3 (serveur web local) |
| Carte de capture | UGREEN 25854, HDMI → USB 2.0 (1080p non compressé à 10 i/s, ou MJPEG) |
| Mac (récepteur) | macOS ; Python 3 + numpy, Rust (cargo), Swift (outils Xcode) |
| Canal retour | CPC (ESP32-S3 en USB + hub local sur le Mac, port 8777), voir plus haut |
| Pour la vidéo | Node.js ≥ 22, Google Chrome, ffmpeg (`--film` seulement) |

Sur le PC A, l'écran HDMI doit être en mode **Étendre** (pas Dupliquer : voir les
mesures). Rien d'autre à installer : `hdmidown` copie l'émetteur dans
`%USERPROFILE%\hdmidown` et lance Edge sur l'écran HDMI.

```bash
capture/build.sh                     # construit « HDMI Capture.app » (dans build/)
(cd recv && cargo build --release)   # construit le récepteur
```

Au premier lancement, macOS demande l'accès Caméra pour **HDMI Capture.app** : il ne
l'accorde qu'à une appli qui déclare cet usage, d'où ce petit paquet. Le reconstruire
redemande l'autorisation.

## Utilisation

```bash
./hdmidown get 'C:\chemin\vers\fichier.zip'                    # → ~/Downloads/hdmidown/ (profil paire)
./hdmidown get 'C:\…\fichier' --out ./recus --profil couleur   # ou paire17, brut, mjpeg
./hdmidown get 'C:\…\fichier' --set lo=38 --set hi=217         # réglage d'essai d'un profil (JSON)
./hdmidown get 'C:\…\fichier' --film demo/film.mp4             # filme le démonstrateur (voir plus bas)
./hdmidown etat
./hdmidown stop                                                # émetteur au noir, capture arrêtée
```

`get` vérifie le hub, lance la capture si besoin, met l'émetteur à jour sur le PC A,
puis lance le récepteur. Variables d'environnement :

| Variable | Rôle | Par défaut |
|---|---|---|
| `HDMIDOWN_TARGET` | nom du PC A dans le hub CPC | la première cible du hub |
| `HDMIDOWN_REMOTE` | dossier de l'émetteur sur le PC A | `%USERPROFILE%\hdmidown` |
| `HDMIDOWN_RECV` | options d'essai du récepteur, ex. `--test-perte 500` (perd un paquet sur 500 au 1er passage) | — |

Pendant un transfert : **tableau de bord** sur <http://127.0.0.1:8790/> (image
capturée, état de chaque bande, progression, débit, bruit, carte des paquets) et
**démonstrateur** vertical 9:16 sur <http://127.0.0.1:8790/insta>.

Hors matériel, `tools/sim.js` simule toute la chaîne (carte comprise : filtre, bruit,
sous-échantillonnage de la couleur) pour essayer un réglage.

## Ce qui limite le débit

1. **La carte (USB 2.0)** : ~41 Mo/s de pixels. Non compressé, c'est du 1080p à
   **10 i/s au plus** (`yuvs`). À 60 i/s, il faut passer par le MJPEG : le JPEG abîme
   les détails fins (bruit σ ≈ 8 contre 0,6 en brut : seul le noir/blanc passe) et,
   sur des données denses, sature l'USB (la carte retombe à ~30 i/s).
2. **L'information par image** : 9 bits par pixel (18 par paire : 5 sur chaque Y,
   4 sur Cb et 4 sur Cr, qui n'ont qu'un échantillon chacun par paire de pixels),
   moins préambules et Reed-Solomon (3 %) → 2,25 Mo par image. Le bruit (σ ≈ 0,45
   code sur Y, Cb et Cr, plus les défauts de forme du filtre de la carte) impose
   ~5 à 6 codes entre niveaux de Y ; un bit de plus sur un canal diviserait l'écart
   par deux.
3. **La gamme RGB** : avec une boîte de couleur fixe, la couleur n'a de place
   qu'autour du gris moyen (près du noir ou du blanc, R, G ou B sortiraient de
   0–255) : Y était resserré sur 70–185 (profil `couleur`). Le mode paire recentre
   la boîte de chroma de chaque paire selon sa luminance affichée (couleur vers le
   bleu-rouge sur le sombre, vers le jaune-vert sur le clair), ce qui ouvre Y à
   30–225 avec les mêmes amplitudes (±37 sur Cb, ±43,5 sur Cr).
4. Le produit, 2,25 Mo × 10 i/s = 22,5 Mo/s, est atteint : chaque image capturée
   est unique et décodée.
5. **Le dessin sur le PC A** : 71 ms par image sur le CPU, pour 100 ms disponibles ;
   d'où le GPU (`sender/gpu.js`) : symboles, précompensation du filtre de la carte
   (filtre de 21 coefficients, identique à la résolution exacte) et couleur, en 19 ms.
   Sans WebGL2, retour automatique au CPU.
6. **La phase émetteur ↔ capture** et les pertes : voir
   [Renvois, phase et canal retour](#renvois-phase-et-canal-retour).

Piste restante : une carte USB 3.0 (1080p60 non compressé, ~6×).

## Ce que la carte fait à l'image (mesures)

- **Elle n'alimente son entrée HDMI que pendant une capture** : sans capture,
  Windows ne voit pas d'écran. `tools/keeper.py` la garde ouverte en permanence.
- **Écran en veille = plus de signal** : Windows éteint ses écrans après quelques
  minutes sans clavier ni souris, et la carte capture alors un noir uniforme (Y = 7,
  Cb = Cr = 128), comme sans câble. L'émetteur garde l'écran allumé (Wake Lock) et
  `hdmidown get` bouge la souris d'un pixel au démarrage pour le réveiller.
- **Filtre de netteté horizontal fixe** : pixel capturé ≈ 1,445·soi − 0,224·(gauche +
  droite) + 6,4, résidu σ ≈ 0,56. Aucun mélange vertical.
- L'émetteur affiche donc **T⁻¹·image** (`preEq` dans `codec.js`, filtre RIF dans
  `gpu.js`) : T⁻¹ est un lissage à poids positifs, l'image reste dans 0–255 et la
  carte restitue les niveaux voulus, sans écrêtage ni bruit amplifié. Les 2 colonnes
  de chaque bord (mal reproduites) ne portent pas de données.
- **Couleur** (`sender/chroma.html` + `tools/chroma.py`) : matrice BT.709 exacte,
  chroma ×1,08, **aucune fuite vers Y** (0,002), bruit σ ≈ 0,45 code comme Y. En
  4:2:2, Cb est pris sur le pixel pair et Cr sur l'impair, filtre (¼, ½, ¼) : avec une
  couleur par paire, Cb_k = ¾ cb_k + ¼ cb_(k−1) et Cr_k = ¾ cr_k + ¼ cr_(k+1). Le
  récepteur retire le quart du voisin déjà décidé (décision avec retour).
- **Bruit de Y** mesuré σ ≈ 0,87 code : 0,45 de bruit temporel, 0,32 d'arrondi à
  l'émission, ~0,67 non expliqué.
- Elle n'accepte que 24/25/30/50/60/120 Hz : en **Dupliquer**, Windows garde les
  75 Hz de la dalle du portable et la carte ne reçoit rien ; en « HDMI seulement »
  non plus (cause inconnue). **Seul « Étendre » marche** : l'écran HDMI est un 2e
  écran en 1080p60, l'émetteur s'y place tout seul.

## Format des images

Image découpée en **45 bandes de 24 lignes : une bande = un paquet**, décodable
seule (une image déchirée ne perd que la bande coupée). Paquet = en-tête (`HD`,
version, type, session, index, longueur) + données + CRC-32, réparti dans des mots
Reed-Solomon (254, 246) entrelacés octet par octet. Paquet 0 = méta (nom, taille,
SHA-256, nombre de paquets), au format JSON.

**Mode paire** (`paire`, `paire17`) : chaque paire de pixels porte un index de K bits
lu en base mixte, (y0, y1, cb, cr) parmi Ly·Ly·16·16 combinaisons (K = 18 pour
Ly = 32). L'émetteur précompense Y (T⁻¹), en déduit la luminance affichée des deux
pixels, et centre la boîte de chroma de la paire pour que R, G et B restent dans
0–255 ; le récepteur refait le même calcul à partir de ses décisions sur Y, puis
décide Cb et Cr (décision avec retour). Préambule de chaque bande : 64 paires
connues, Y = (2q, 2q+1) mod Ly et chroma `preSym(q)`, une permutation par bloc de 16
paires décalée d'un bloc à l'autre ; il donne au récepteur gain et décalage de Y, Cb
et Cr. Les octets du paquet sont brouillés (XOR d'une suite xorshift32 fixe).

Deux pièges trouvés sur le matériel, absents de la simulation :
- avec Ly = 32 = 2 × 16, un préambule de chroma « q mod 16 » montait en même temps
  que Y : le calage du gain de Cb devenait mal posé (1,02 au lieu de 1,08) et tout
  échouait. D'où `preSym`, et le calage ignore les paires que l'émetteur a dû écrêter ;
- un paquet plein de zéros (le paquet méta, la fin d'un fichier) donnait des paires
  toutes au Y le plus sombre avec la chroma extrême, écrêtées à 99 % : d'où le brouillage.

Les autres profils : `couleur` (4 bits de Y par pixel + 4 + 4 bits de chroma par
paire), `brut` (32 niveaux de gris par pixel), `mjpeg` (noir/blanc à 60 i/s).

## Renvois, phase et canal retour

`cmd.json`, sur le PC A, pilote l'émetteur (relu toutes les 100 ms) :

```json
{"mode": "send", "file": "files/x.bin", "session": 1234, "ly": 32, "lo": 30, "hi": 225,
 "pre": [1.445, -0.224], "gpu": true, "smart": true, "smartw": 3,
 "need": null, "phase": 0, "then": null}
```

- **`need`** : après le premier passage, la liste des paquets manquants ; l'émetteur
  ne renvoie plus qu'eux, en boucle, jusqu'à la fin.
- **`then`** : pendant le premier passage, les paquets **déjà** perdus (l'émetteur
  envoie dans l'ordre : tout ce qui manque sous le plus grand index reçu est perdu).
  L'émetteur les enchaîne dès la fin de sa file, au lieu de tout reprendre au début
  en attendant `need` : un paquet perdu coûtait ~0,5 s, il ne coûte plus qu'un paquet.
- **`phase`** : l'émetteur change d'image toutes les 100 ms, la carte capture toutes
  les 100 ms. Si les deux instants tombent presque ensemble, le moindre écart fait
  capturer une image deux fois et en sauter une : sans correction, 1 transfert sur 4
  tombait à 15–20 Mo/s. Le récepteur repère une image en double au premier passage et
  incrémente `phase` ; l'émetteur décale alors sa cadence d'une demi-période.

Sur une trentaine de transferts depuis : 25 à 22,5 Mo/s, 3 entre 21 et 21,4 Mo/s, et
2 plus lents (16 et 18,5 Mo/s) où les doubles revenaient malgré plusieurs décalages,
cause non élucidée. Le titre de la fenêtre de l'émetteur compte ses images en retard,
celles parties sans image prête et les décalages reçus : il est resté à zéro retard sur
les essais suivants.

## Démonstrateur et vidéo

`http://127.0.0.1:8790/insta` : une page verticale 9:16 pour les réseaux : capture
réelle en couleur avec un **effet de lecture** (une ligne balaie l'image ; au-dessus
d'elle, les bandes décodées s'allument en vert), débit animé, progression, courbe de
débit, chaîne PC → HDMI → carte → Mac, bandeau « Fichier identique au bit près » à
la fin.

```bash
./hdmidown get 'C:\…\fichier' --film demo/film.mp4                  # transfert filmé
node tools/film.js demo/film.mp4 --rejouer demo/film.enr            # refaire le montage
node tools/film.js demo/film.mp4 --rejouer demo/film.enr --son-seul # ne refaire que la musique
```

`tools/film.js` enregistre `/stats` et `/frame` toutes les 100 ms pendant le transfert
(gardés dans `<vidéo>.enr/`), puis **rejoue la page image par image** dans Chrome sans
fenêtre : à chaque 1/30 s, l'état enregistré, les animations avancées d'autant, une
photo. La vidéo est fluide quelle que soit la vitesse de Chrome. Montage : accroche
tapée à la machine (~4 s, sur fond de vraie capture) → transfert → carton de fin
(~4 s), en 1080×1920, H.264, 30 i/s, ~22 s pour 200 Mo.

`tools/musique.py` **synthétise une musique originale** (numpy seul, sans échantillon)
calée sur les instants du film : nappe et battement étouffé pendant l'accroche, montée,
coupure puis impact au flash, roulement jusqu'au premier paquet, groove électro en la
mineur dont le tempo (~124 BPM) est choisi pour que « fichier vérifié » tombe pile sur
une mesure, impact et passage en do majeur à la fin. Mixée à −14 LUFS, crêtes sous
−1 dBTP (norme des réseaux).

## Pistes essayées sans gain

- **720p** : la carte annonce 1280×720 à 25 i/s non compressé, mais n'en livre que
  **22,9** (images toutes les 43,7 ms) : le même plafond USB d'environ 42 Mo/s. Une
  image devant rester affichée plus longtemps qu'une capture, le débit retomberait à
  15–18 Mo/s. Les autres modes non compressés (1360×768 à 20, 1280×960 à 15…) ont
  au mieux le même débit de pixels que 1080p10.
- **Audio HDMI** (`sender/audio.html` + `tools/audio.py`) : la carte a une entrée audio
  stéréo 48 kHz 16 bits, et la capturer ne ralentit pas la vidéo. Mais le Mac en reçoit
  des blocs de 512 trames manquants (~2 %), et Windows ne restitue pas les échantillons
  au bit près (gain 0,988 en mode partagé). Gain possible : 0,19 Mo/s (+1 %) au mieux,
  moins après correction des pertes : pas retenu.
- **19 bits par paire** : il faudrait 46 niveaux de Y (écart 4,3 codes) ou 32 niveaux
  sur Cb (écart 2,4 codes) ; les marges mesurées en 18 bits (Y : 0,2 % des cases à plus
  de 0,4 niveau de leur cible) ne le permettent pas.
- **Correction apprise au récepteur** (selon les voisins) : le bruit de Y ne passe que
  de 0,87 à 0,84 code.

## Fichiers

| Chemin | Rôle |
|---|---|
| `hdmidown` | commande principale (prépare le PC A, la capture, lance le récepteur) |
| `sender/send.html`, `worker.js`, `codec.js` | émetteur : page plein écran, Reed-Solomon dans 6 Web Workers, codage (CPU) |
| `sender/gpu.js`, `gputest.html` | dessin des images sur le GPU (WebGL2) ; comparaison GPU / CPU sur une image |
| `sender/start.ps1` | lance le serveur local et Edge sur l'écran HDMI du PC A |
| `sender/disp.ps1` | modes de l'écran HDMI du PC A (`list`, `set L H Hz`) |
| `capture/hdmicap.swift`, `build.sh` | HDMI Capture.app : images brutes de la carte → TCP |
| `tools/keeper.py`, `k` | garde la carte ouverte, diffuse les images (port 9101), commandes (9100) |
| `recv/` | récepteur Rust : démodulation, Reed-Solomon, CRC, fichier, renvois, tableau de bord, démonstrateur |
| `tools/sim.js` | simulation de toute la chaîne sans matériel (carte simulée) |
| `sender/test.html`, `tools/mires.py`, `grab.py`, `watch.py` | mires et mesure du canal (gris) |
| `sender/chroma.html`, `tools/chroma.py` | mire et mesure du canal couleur |
| `sender/audio.html`, `tools/audio.py` | essai du canal audio HDMI |
| `tools/film.js`, `tools/musique.py` | vidéo verticale du démonstrateur, musique originale |
| `demo/hdmidown-insta.mp4`, `apercu.jpg` | la vidéo (210 Mo en 9,3 s, 22,6 Mo/s) et son aperçu |
