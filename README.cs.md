# Waydive

*English: [README.md](README.md)*

Ovládání počítače umělou inteligencí pro **KDE Plasma 6 na Waylandu**,
s důrazem na soukromí. Model pracuje s aplikacemi jako člověk: přečte, co je
v okně, kliká, píše a mačká klávesy. Modelem může být **Claude** (přes Claude
Code jako MCP server) nebo **lokální vizuální model** na vlastní grafice.

> Stav: **raný prototyp (0.1)**. Klikání a psaní (i s českou diakritikou)
> funguje v Dolphinu na Plasmě 6.8.4. Lokální model (Qwen3-VL-4B) je změřený
> jen mimo plochu, ne na živé ploše. Vyskakovací a kontextová menu model
> zatím nevidí. Co přesně je změřené: [docs/benchmark.md](docs/benchmark.md).

## Co to je, jedním odstavcem

Program v **Pythonu** (asi 2 800 řádků, Python ≥ 3.12, licence Apache-2.0),
který stojí mezi modelem a plochou KDE. Dá modelu krátký textový seznam prvků
aktivního okna (tlačítka, pole, položky, s čísly). Model řekne „klikni na 12“
nebo „napiš tohle do 7“. Program zkontroluje, jestli je akce riziková, když
ano, zeptá se tě, a pak ji provede skutečnou myší a klávesnicí. Sám model
neobsahuje, připojuje se k nějakému.

## Kdy to použít

Až jako poslední možnost. Hýbe skutečnou myší a klávesnicí, takže příkazová
řádka, API, soubory nebo ovládání prohlížeče jsou skoro vždycky lepší cesta.
Hodí se, když úkol jde udělat jen v grafické aplikaci. Totéž MCP server říká
Claudovi.

## Jak to funguje

```
 model ── Claude Code (MCP server, stdio)      ── nebo ──  lokální model (Ollama / llama.cpp, jen localhost)
   │
 řadič: bezpečnostní pravidla → potvrzovací dialog (zenity) → audit log → režim nanečisto
   │
 ├─ vnímání: strom AT-SPI aktivního okna → seznam prvků s čísly
 │           + poloha okna z KWinu (kdotool) → souřadnice na obrazovce
 │           + screenshot přes Spectacle jako záloha
 └─ akce:    AT-SPI akce a vkládání textu, kde je aplikace podporuje,
             jinak myš přes ydotool (uinput) s kontrolou polohy,
             klávesy přes ydotool, text přes AT-SPI nebo schránku
```

### 1. Vidění: strom přístupnosti (AT-SPI)

Aplikace KDE popisují svoje ovládací prvky pro čtečky obrazovky přes AT-SPI.
Program při prvním použití zapne sběrnici přístupnosti a při ukončení ji vrátí
do původního stavu. Projde aktivní okno (okno Dolphinu s ~700 prvky za
~0,18 s), nechá jen viditelné a ovladatelné prvky a vypíše je stručně:

```
window: 'Documents — Dolphin' app: dolphin
  [12] push button 'Create Folder' actions=Press @(812,94)
  [13] text 'Location' value='/home/user/Documents' {focused} @(640,94)
```

Na takový seznam stačí i čistě textový model. Je to rychlejší, levnější a
soukromější než posílat obrázky. Screenshot je záloha pro aplikace nebo
prvky, které nic nepopisují.

### 2. Souřadnice na Waylandu

Wayland aplikacím neprozradí, kde na obrazovce jejich okno je, a AT-SPI dává
souřadnice uvnitř okna. Program se proto zeptá KWinu na polohu okna (přes
`kdotool`), dopočítá výšku titulku (výška rámu z KWinu minus výška okna
z AT-SPI) a převede body na souřadnice obrazovky. Screenshoty jsou ve
fyzických pixelech (třeba ×1,25), na převod je jedna funkce.

### 3. Klikání s kontrolou polohy

`ydotool mousemove --absolute` na Plasmě mine o stovky pixelů, protože ho
zkreslí zrychlení kurzoru. Kurzor se proto posouvá po krocích, po každém
kroku si od KWinu přečte skutečnou polohu a opraví se. Změřeno: přesnost
±1 px za 0,07–0,10 s, i přes dva monitory. Když aplikace nabízí AT-SPI akci
(třeba „Press“ u tlačítka), použije se ta místo myši.

### 4. Psaní na Waylandu

`ydotool type` posílá kódy kláves podle americké klávesnice, takže znaky
s diakritikou (a cokoli při zapnuté české klávesnici) vyjdou špatně. Text se
proto vkládá přes AT-SPI, kde to pole umí, jinak přes schránku (`wl-copy`
a Ctrl+V, původní obsah schránky se vrátí). Klávesy a zkratky (`ctrl+l`,
`enter`) jdou přes ydotool.

### 5. Rozhodování: Claude, nebo lokální model

* **Claude přes Claude Code.** `waydive-mcp` je MCP server s nástroji
  `observe`, `screenshot`, `click`, `click_in_screenshot`, `type_text`,
  `press_key`, `scroll`, `launch_app`, `open_path` a `focus_window`. Nástroje,
  které něco dělají, rovnou vrátí nový seznam prvků, takže jeden krok je
  obvykle jedno volání. Smyčku řídí Claude Code. Obsah oken, který mu dáš
  vidět, jde do Anthropicu jako součást konverzace.
* **Lokální model.** `waydive-run "úkol"` řídí smyčku sám, s vizuálním modelem
  na OpenAI-kompatibilním endpointu na tomhle počítači (výchozí je Ollama;
  jinou než lokální adresu kód odmítne). Dva režimy: `tree` (seznam prvků jako
  text) a `vision` (screenshot, model vrátí bod). Výchozí model
  Qwen3-VL-4B-Instruct se vejde do 8 GB grafiky v notebooku. Viz
  [docs/local-models.md](docs/local-models.md).

## Bezpečnost

* **Nic se neschvaluje automaticky.** Akce v terminálu, v poli pro heslo,
  u čehokoli, co vypadá jako platba (klíčová slova, čísla karet přes Luhnův
  test) a v oknech polkitu, KWalletu, pinentry, KRunneru a správců hesel
  potřebují tvoje „Povolit jednou“ v dialogu. Výchozí tlačítko je zamítnout,
  bez odpovědi do 60 s se akce zamítne.
* Riziko se posuzuje podle prvku, se kterým se opravdu pracuje: podle čísla
  prvku, prvku pod kliknutým bodem, nebo prvku s fokusem u psaní a kláves.
* Vždy jen jedna akce. Dokud je otevřené potvrzení, ostatní akce se odmítnou,
  takže si model nemůže schválit sám.
* Číslo prvku se odmítne, když se od posledního pohledu změnilo aktivní okno.
* `WAYDIVE_DRY_RUN=1`: model plochu vidí, ale nic se neprovede.
* **Žádná telemetrie.** Lokální záznam (`~/.local/state/waydive/`,
  práva 0700) obsahuje každou akci s časem, psaný text jen jako délku.

## Instalace

Arch Linux, Plasma 6, Wayland. Systémové balíčky:

```bash
sudo pacman -S --needed at-spi2-core python-gobject kdotool ydotool spectacle wl-clipboard zenity
systemctl --user enable --now ydotool   # uživatel musí být ve skupině "input"
```

Python (venv potřebuje systémové balíčky kvůli `gi`/Atspi):

```bash
git clone <adresa-repa> waydive && cd waydive
python -m venv --system-site-packages .venv
.venv/bin/pip install -e ".[dev]"
.venv/bin/pytest            # 27 testů, plochu nepotřebují
```

### S Claude Code (binárka v Rustu, doporučeno)

```bash
sudo pacman -S --needed at-spi2-core kdotool spectacle wl-clipboard zenity rust
cd rust && cargo build --release && cd ..       # -> rust/target/release/waydive
claude mcp add --scope user waydive -- "$PWD/rust/target/release/waydive" mcp
claude mcp list                                 # waydive: ✓ Connected
```

Binárka potřebuje zápis do `/dev/uinput` (skupina `input`), `ydotoold` ne.
Zkušební režim, který plochu vidí, ale nic nemění: před `--` přidej
`-e WAYDIVE_DRY_RUN=1`. Odebrání: `claude mcp remove --scope user waydive`.
Registrovaný má být jen jeden server `waydive` (Rust, nebo Python, ne oba).

Pak stačí říct, co chceš, třeba česky:

> *Otevři v Dolphinu Stažené a najdi poslední PDF.*
> *V Nastavení zapni noční barvy.*

Server Claudovi sám vysvětlí, jak postupovat (instrukce MCP), a kromě
základních nástrojů má i nástroje na úrovni úkolu: `list_apps` (otevřená okna,
nainstalované aplikace, uživatelské složky), `open_path` (bere i „Stažené“,
„Downloads“, „~/x“), `wait_for`, `find` a `click_text` (podle viditelného
popisku, bez ohledu na velikost písmen a diakritiku), `app_actions` /
`app_action` (libovolný příkaz z menu KDE aplikace přes D-Bus, bez otevírání
menu) a `guide` (postupy a
zkratky pro Dolphin, Kate, Nastavení, Konsole, Okular, souborové dialogy,
aplikace v liště a prohlížeče). `launch_app` u aplikace, která běží jen jako
ikona v liště, vrátí její okno přes D-Bus. Prompt MCP `do` (v Claude Code `/mcp__waydive__do <úkol>`) zabalí
jednu větu do tohoto postupu. Samotné načtení serveru na plochu nesahá;
přístupnost se zapne při prvním nástroji a po skončení serveru se vrátí.

### Na Windows (napsáno, zatím nespuštěno)

Binárka v Rustu se sestaví i pro Windows 10/11 se stejnými 17 nástroji MCP:
UI Automation místo AT-SPI, `SendInput` místo uinput, systémové okno pro
potvrzení (výchozí Ne, vypršení času = Ne) a bezpečnostní pravidla pro Windows
(PowerShell/cmd, okna UAC a přihlášení, `del /s`, `Remove-Item -Recurse` …).
Z Linuxu projde typovou kontrolou, ale **na Windows ještě neběžela**. V PowerShellu:

```powershell
cd waydive\rust; cargo build --release
claude mcp add --scope user waydive -- "$PWD\target\release\waydive.exe" mcp
```

Instalace, rozdíly a co ověřit při prvním spuštění:
[docs/windows.md](docs/windows.md).

### S Claude Code (Python)

```bash
claude mcp add --scope user waydive -- "$PWD/.venv/bin/waydive-mcp"
```

Stejné základní nástroje, bez nástrojů na úrovni úkolu a bez vyskakovacích menu.

### S lokálním modelem

```bash
sudo pacman -S ollama-cuda && sudo systemctl enable --now ollama
ollama pull qwen3-vl:4b-instruct-q4_K_M    # ne holé qwen3-vl:4b (pomalá „thinking“ verze)
.venv/bin/waydive-bench check                 # běží endpoint a je tam model?
.venv/bin/waydive-run "V Dolphinu otevři složku projekty"
.venv/bin/waydive-run --mode vision "Klikni na tlačítko Hledat"
.venv/bin/waydive-run --dry-run "…"           # jen rozhodne, nic neprovede
```

## Omezení (0.1)

* Vyskakovací a kontextová menu zatím ve stromu nejsou (screenshot nebo klávesy).
* Některé zkratky v testu nefungovaly (Nová složka v Dolphinu přes F10 / Ctrl+Shift+N).
* AT-SPI vkládání textu vloží text vedle výběru, místo aby ho nahradilo.
* Skryté záložky se můžou hlásit jako viditelné, v seznamu pak bývají duplicity.
* Vložený text zůstane v historii schránky Klipperu.
* Přepínač přístupnosti se vrátí při běžném ukončení a SIGTERM, ne při SIGKILL.
  Při více serverech naráz (jeden na každou session Claude Code) ho vypne ten,
  který ho naposledy zapnul; ostatní ho při dalším pohledu zase zapnou.
* Aplikace spuštěné před zapnutím přístupnosti může být potřeba restartovat.
* Testováno jen na jednom počítači (Arch, Plasma 6.8.4, dva výstupy se škálou 1,25).

## Verze v Rustu (náhled)

Ve složce [`rust/`](rust/README.md) je přepis do jedné binárky (`waydive mcp |
run | bench | apps`) se stejnými bezpečnostními pravidly a 10 základními
nástroji MCP jako verze v Pythonu. Navíc má nástroje na úrovni úkolu popsané
výše, akce z menu aplikací přes D-Bus, pokus o čtení vyskakovacích menu
(neověřený, viz níže) a odmítne kliknout, když myší hýbe někdo jiný.

* Ověřeno živě (jeden počítač, 21. 12. 2026): `observe` v Dolphinu shodný s
  Pythonem; kurzor přes uinput na ±1 px za 35–106 ms; přepínač přístupnosti
  se po skončení serveru vrátí; nástroje na úrovni úkolu (`list_apps`,
  `open_path`, `wait_for`, `find`, `click_text`) v Dolphinu; skriptované úlohy
  benchmarku 6/6: otevírání složek, nová složka přes akci z menu aplikace,
  vložení cesty, psaní a uložení v Kate, přepnutí okna, hledání v Nastavení.
* Známá omezení, živě neověřené: **vyskakovací a kontextová menu** (Qt je
  neuvádí mezi potomky aplikace; sledování událostí AT-SPI je napsané, ale
  živým během zatím neprošlo, takže klávesy nebo screenshot); **úlohy řízené
  lokálním modelem** (`waydive run`, `bench tasks --decider local`: zatím
  0/2); `waydive mcp` zaregistrovaný v Claude Code; kontrola ruky na myši.
  95 jednotkových testů plochu nepotřebuje. Podrobnosti:
  [docs/live-tests.md](docs/live-tests.md).

## Benchmark

`waydive-bench` bez `--live` na plochu nesahá. Úlohy běží v pokusné složce
`~/waydive-bench`; `--decider scripted` měří ovládání bez modelu; `synthetic`
zkouší model na vygenerovaném obrázku. Výsledky:
[docs/benchmark.md](docs/benchmark.md).

## Licence

Apache-2.0. Inspirováno myšlenkou (ne kódem) projektu
[Open Skydive](https://github.com/Valen-Team/open-skydive).
