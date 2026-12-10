# Istruzioni per gli agenti

## Qualità del codice

- Il codice di produzione deve essere organico, pulito ed elegante, con un'architettura studiata.
  I pattern di design si usano quando migliorano comprensione, leggibilità e manutenibilità:
  strategy, registry, tipi di valore piccoli, stadi puri di una pipeline.
- Un pattern serve la chiarezza, mai la cerimonia: nessuna astrazione senza un secondo uso o un
  beneficio di lettura evidente.
- Il codice di misura usa e getta può restare semplice, ma va dichiarato come tale. Tutto ciò che
  entra in un crate ha una struttura di moduli progettata, tipi piccoli e focalizzati, e test
  guidati dai dati.

## Estrattore dei percorsi dalle sessioni

- La decisione e le misure sono nella revisione 3 della specifica
  `docs/superpowers/specs/2026-11-13-session-path-discovery-design.md`. Sono parser deterministici
  con un registro delle evidenze per sessione; nessun modello locale, perché SmolLM2-135M e
  LFM2.5-350M inventano molti più percorsi di quanti ne trovino. Non riaprire la questione del
  modello senza un buco misurato su un campione nuovo.
- `bench/path-extractor/` è il prototipo di misura in Python (`extract.py`, `evidence.py`,
  `bench.py`, `real.py`, `harvest.py`, fixture in `crates/xiox-project/tests/data/shell-events.toml`). Va riscritto in Rust in
  `crates/xiox-project` con la struttura del codice della specifica.
- I due campioni reali da 180 comandi (sviluppo, seed 7; verifica, seed 2026) sono già stati
  usati. Una nuova regola (directory di output da variabili d'ambiente, PowerShell eseguito dal
  tool Bash, altri flag di output, `ForEach-Object`) si misura solo su un campione nuovo,
  etichettato alla cieca.
- I comandi reali delle sessioni non entrano mai nel repository: restano in cartelle temporanee.
- Stato del port in Rust (`crates/xiox-project/src/provenance`, in `main` dal 2026-11-16): le
  divergenze volute dal prototipo sono D1–D15, documentate nei commenti del codice e nelle classi di
  `bench/path-extractor/real.py parity` (D14 è solo dell'oracolo: il flag `loop` che il prototipo
  legge nel testo). D3: il taglio a 4.000 caratteri è solo della copia salvata, il comando è stato
  eseguito intero; si scarta solo il comando semplice con una parola al taglio. D15: il tool
  `shell` di OpenCode su Windows esegue PowerShell.
- Parità sulla cronologia reale (Step 3 del piano
  `docs/superpowers/plans/2026-11-15-shell-path-extractor.md`), 2026-11-16, sul `calls.jsonl` del
  2026-11-15: 94.862 chiamate shell e 20.818 cartelle, 0 differenze di chiamata fuori dalle classi;
  restano 8 cartelle OpenCode in cui il prototipo, leggendo PowerShell come Bash, toglie le barre
  rovesciate (Rust è giusto, D15 non le attribuisce ancora). Nessun candidato Rust contiene
  caratteri impossibili in un percorso Windows (erano 48 prima di D12). Le classi sono state
  allargate guardando questi stessi dati: su una cronologia nuova vanno rilette con sospetto.
- `MukadeSessions::call_reader()` è il lettore da usare in `analyze`: una copia del database di
  OpenCode per analisi, timeout reale (120 s) e tetto sull'output per ogni `dump`.
- Cronologia in `xiox analyze` (piano `docs/superpowers/plans/2026-11-16-history-analysis.md`,
  `crates/xiox-project/src/history`): `analyze` legge le sessioni del progetto, dei worktree e
  delle copie, ordinate per attività, dentro un budget (`BUDGET` in `history/queue.rs`: 600
  sessioni, 250.000 chiamate, 240 s). Tarato il 2026-11-16 con
  `cargo run -j 1 -p xiox-project --example session_probe -- <progetto>` sugli store reali di
  `C:\Users\alfio`: su un progetto con 2.271 sessioni collegate il tetto di 250 scattava a 241
  sessioni lette in circa 60 s (0,25 s a sessione, 28.704 chiamate); con 600 si resta sotto i
  240 s, che restano la vera protezione. Il primo avvio paga circa 35 s per la cache vuota
  dell'elenco di Mukade. Nuove misure solo su richiesta esplicita dell'utente. `--no-history` la
  disattiva. La categoria `scratch` è solo da rivedere: non si rimuove fino al passo 4 (conferme,
  `--yes`, contenitori, worktree `danger`, sorgente riscritta, cartella condivisa).
- Misura, 2026-11-16, su un campione nuovo etichettato alla cieca: le 113 chiamate reali in cui
  Rust e prototipo danno candidati diversi per D11, D12 o D13 (D10 non cambia mai i candidati),
  esclusi i due campioni precedenti. Rust con D3 fine e D15, contro il prototipo:
  - comandi interi (38): 131/145 percorsi contro 30/145; Rust non inventa nulla (i suoi 38
    candidati fuori dalle etichette sono tutti `sed -i`, che le etichette non contavano), il
    prototipo ne inventa 50;
  - comandi tagliati (58): 103/113 contro 88/113; Rust ha 9 candidati fuori dalle etichette, tutti
    il bersaglio di `cat > f <<'E'` col corpo tagliato, che il comando reale ha scritto e le
    etichette hanno lasciato vuoto; il prototipo ne inventa 49;
  - tool `shell` di OpenCode (17): 22/22 contro 12/22; Rust 0 inventati, il prototipo 29.
- Etichette: `sed -i` è una scrittura, e un heredoc col corpo tagliato scrive comunque il suo
  bersaglio. Le prossime istruzioni agli etichettatori lo devono dire.
- Passo 4, selezione e pulizia (piano `docs/superpowers/plans/2026-11-16-step4-selection-cleanup.md`,
  ramo `feat/step4`): schema 2 e livello `danger` di `xiox-project` (non di `xiox_model`), rischi per
  categoria in `history/danger.rs`, una sola ammissione `clean/admit.rs` per `select` e per la
  riconvalida, `--confirm-danger` e domanda per voce nella CLI. Alla pulizia la cronologia si
  rilegge solo se la scansione mostrata l'aveva letta (`--no-history` vale anche lì); identità
  della cartella, rischi e metodo devono restare quelli confermati. Le cartelle `danger` vanno
  solo nel Cestino, i worktree solo con `git worktree remove`. Il desktop non mostra voci della
  cronologia.
- Passo 5, verifica integrata (piano `docs/superpowers/plans/2026-11-17-step5-integrated-verification.md`,
  in fondo la mappa dei 15 casi di accettazione e dei test che li provano). Due cose da sapere:
  - `crates/xiox-cli/tests/sessions.rs` fa girare il vero `xiox` con il vero `mukade` su una
    home finta: `SessionWorld` imposta `USERPROFILE`, `LOCALAPPDATA` e `TEMP` propri e toglie le
    variabili degli store. Sta in un binario di test a parte perché, in parallelo ai test di
    `observe` e MCP, ne spinge la prima analisi oltre i 30 s di attesa.
  - `analyze_project_in` (build di debug con `XIOX_SEARCH_ROOTS`) legge la cronologia come
    `analyze_project`.
  `gitref.rs`: git non viene interrogato su un repository candidato il cui `.git`, `commondir`,
  `alternates` o file inclusi escono dai dischi locali fissi, passano per un link o finiscono in
  una cartella cloud. L'osservatore resta senza cronologia. Le misure sugli store reali del
  passo 5 non sono state fatte: solo su richiesta esplicita.
- Test della pulizia: nessun test raggiunge il Cestino reale (le cartelle in modalità Cestino
  passano dal `ParallelRemover`, non dalla `Trash` finta), salvo `recycle_mode_moves_tree_to_bin`
  di `xiox-cleaner` e `a_confirmed_danger_folder_goes_to_the_real_recycle_bin` della CLI, che
  svuotano dal Cestino la voce che hanno creato prima di ogni controllo. Una cartella `danger` si
  prova con `dry_run: true`, salvo quel test controllato; una rimozione vera si prova solo su una
  cartella che non è `danger` (per una `named`, un clone pulito di un repository estraneo). La fixture `env()` ha l'orologio due giorni
  avanti: ciò che il test crea non è attività recente, salvo un orologio proprio.
- Limiti di Mukade trovati il 2026-11-15:
  - `list pi` dà lo stesso id `session` a 50 sessioni;
  - 7 catene di subagent di Claude Code vengono rifiutate;
  - `dump opencode` richiede l'`opencode.exe` nativo (`--opencode-exe`) e `USERPROFILE`/`TEMP`
    senza prefisso `\\?\`. Il database di OpenCode si legge da una copia, mai dall'originale.

## Git

- I rami sono due, e solo due: `main` (ciò che si rilascia) e `develop` (dove si integra). Si lavora sempre su
  `develop`, o su un ramo breve che parte da `develop`, torna in `develop` e poi si cancella. Nessun altro ramo, né
  locale né su GitHub.
- `main` cambia solo con la pull request `develop` → `main`, aperta e unita dal proprietario con un merge commit:
  niente push, squash o rebase (il ruleset su `main`).
- Un push in `develop` non costruisce nessun programma. Avviato a mano su `develop` (`gh workflow run release.yml
  --ref develop`, o «Run workflow» su GitHub), `.github/workflows/release.yml` (con accanto `release-plan.yml`,
  `release-desktop.yml` e `release-publish.yml`) lo costruisce con la build di release della suite
  (`.github/scripts/build.mjs`, da ciò che dice `.github/release.json`, su Windows: l'installer di
  `release\installer\` e uno zip portabile con tutto `release\` in una cartella, nessun programma sciolto), con la versione che i file contengono e un profilo veloce (`lto = false`,
  `codegen-units = 16`: si compilano e si collegano solo i crate di Xiox), e lo pubblica come pre-release
  `dev-<commit>`; restano le dieci più recenti. È un programma da provare, non quello ottimizzato.
- Prima della pull request, su `develop`: `node .github/scripts/release.mjs bump <patch|minor|major>` scrive la
  versione successiva in ogni file che `.github/release.json` elenca, e `CHANGELOG.md` riceve la sezione
  `## <versione>`: che cosa cambia per chi usa l'app. La pull request ha un testo. Il controllo «version and
  changelog» la rifiuta senza; si unisce quando quel controllo e Verify sono verdi.
- Il merge costruisce il programma con il profilo release di `Cargo.toml` e pubblica il tag `v<versione>` e la sua
  GitHub Release, con la sezione di `CHANGELOG.md` come note. In `main` non si committa nulla. Una versione pubblicata
  non si sostituisce e il suo tag non si sposta; se la build fallisce non si pubblica nulla.
- Mai creare un tag o una release a mano, e mai cambiare una versione se non con `release.mjs bump` su `develop`.
- Una release di Sigrid o di Imago arriva in `develop` con `.github/workflows/suite.yml` (lo stesso file in Imago, Mukade,
  Xiox, Muro, Daodan e Chrysalis, con `.github/scripts/suite.mjs`): ogni giorno, o con `gh workflow run suite.yml`, porta
  i pin all'ultima release (gli indirizzi dei tarball e le loro voci nei lockfile, il tag di `imago-shell` e il suo commit),
  li porta in `develop` con un commit e avvia i controlli
  che `.github/suite.json` nomina. Un lockfile non si aggiorna mai con un'installazione sul computer del proprietario.

## Controlli minimi su develop (regola del proprietario, 2026-12-04)

«In develop i test devono essere minimi, sia in termini di tempo che di risorse che di soldi, di costo.»

- Verify (`.github/verify.json`) ha due job. `checks`, su `ubuntu-latest`: `imago-check`, `sigrid-check`, `tsc --noEmit`,
  `npm test`, il controllo di `Cargo.lock` e `cargo test` dei crate i cui test passano su Linux (`xiox-disktree`,
  `xiox-sessions`, `xiox-uninstall`). `windows`, su `windows-latest` (costa il doppio, e resta solo perché `xiox-rules`, `xiox-core`,
  `xiox-sentinel` e `xiox-ui` non compilano fuori da Windows): `cargo clippy -p xiox-ui` e `cargo check` di tutto il
  workspace, senza test e senza build (la pagina è una cartella `dist` vuota).
- I controlli pesanti sono nella release, prima della build e sullo stesso runner (`prepare` di `.github/release.json`):
  lo smoke test di Playwright (`npm run smoke`) e `cargo test` di tutti i crate. La build della release costruisce già
  l'app e l'installer: in Verify non si costruiscono più `xiox-ui.exe`, la versione amministratore né l'installer.
- Un controllo nuovo entra in Verify solo se è veloce, economico e gira su Linux; altrimenti va nella release.

## Where the no-build rules apply (the owner, 2026-11-25)

- The two rules below ("Rust is built and tested on GitHub only" and "Nothing is compiled on this machine") are for the
  owner's own computer, where Codex, Claude Code or any other agent runs locally: nothing is compiled, built, linted or
  tested there.
- A cloud session (Claude Code on the web, or an agent in a container; its system prompt says it runs in a remote execution
  environment) is not that machine. There an agent may install dependencies, compile, build, lint and run the tests
  (`npm ci`, `tsc`, `vite build`, `npm test`, `cargo` where the platform allows it). What only Windows or the release can
  prove (the native window, the installer) is still proved by GitHub Actions: push to `develop` and read the run.
- When it is not clear which machine it is, treat it as the owner's computer and compile nothing.

## Rust is built and tested on GitHub only (the owner's absolute rule)

- Never run `cargo` on this machine: no `cargo build`, `cargo test`, `cargo clippy`, `cargo check`, `cargo run`,
  `cargo doc`, no `tauri dev`, no `tauri build`, and no npm or batch script that calls them. `cargo fmt` is the
  only exception.
- Rust is compiled, linted and tested only by GitHub Actions. To know whether Rust code is right, push to
  `develop` and read the run (`gh run watch`, `gh run view --log-failed`).
- A program needed on this machine is taken from a release or a workflow artifact (`gh run download`), never
  built here.
- This holds for every agent and every subagent. A plan, a skill or a brief that says to run cargo locally is
  wrong on that point: write the code and the tests, do not run them, and say they wait for CI.

## One look for the whole suite (the owner's rule, 2026-11-23)

Every app of the suite (Daodan, Xiox, Shinatama, Mukade, Muro and the others on Sigrid) has the same look and feel:
the same surfaces, shadows, spacing, type and motion, and the same component for the same need. What is the app's own
is its layout, which follows its functions, its accent and its icon.

- The suite's design system is Sigrid (`acaprino/sigrid`). The UI uses only its components: it makes no component of
  its own that draws (no stylesheet, no class, no primitive, no copy or restyling of a part of the design system); the
  app's code composes the design system's components into screens and wires them to its data.
- The app adapts to the design system, never the other way round. Sigrid changes only when a component or a primitive
  that a function needs is really missing: it is then added to Sigrid, generic, for every app. The app's former look
  is no reason to change Sigrid.
- The base of the app is Imago, the suite's shell in Xiox's style (window, title bar, frame, commands, palette, theme,
  notices), built with Sigrid; Sigrid gives the components. The app brings only its screens, made of Sigrid's
  components, and has no shell, window, frame or look of its own. What is missing in the shell is added to Imago, what
  is missing in a component is added to Sigrid. The app has no shell of its own: it stands on Imago.

## UI: Imago

Before UI work, read node_modules/@acaprino/imago/docs/design-file.md and the files it references.
The frame is the shell's (AppWindow of @acaprino/imago). Lay out with Sigrid's parts: write no class, no style and no stylesheet,
and no component that draws; a part Sigrid lacks is added to Sigrid (`node_modules/@acaprino/sigrid/AGENTS.md` and `DESIGN.md`, and its
`agents/catalog.json` for the props).
Apply its tokens and confirmed design choices within the requested scope. Report conflicts and keep unresolved choices explicit.
Run npx imago-check and npx --no sigrid-check apps/desktop/src (the rule own-class is on, `sigrid-check.config.json`) before you say UI work is done.

## Nothing is compiled on this machine (the owner's absolute rule)

- Never compile, build, lint or run a test that needs a build on this machine: no `cargo`, `tauri`, `tsc`, `vite build`,
  bundler or compiler; no npm, batch or shell script that calls them (`npm run build`, `npm test` when it builds first,
  `npm run verify`); and no `npm install` or `npm ci` that runs a dependency's `prepare` script (a dependency taken from
  git compiles itself). `cargo fmt` stays allowed where a project already allows it.
- Everything is compiled, linted and tested by GitHub Actions: push to `develop` and read the run (`gh run watch`,
  `gh run view --log-failed`). A program needed here is taken from a release or a workflow artifact (`gh run download`),
  never built here.
- The one exception is an explicit request of the owner, in that very request, to build or test locally. An earlier
  approval, a plan, a skill or another agent's brief does not count. This holds for every agent and every subagent: a plan
  or a brief that says to build locally is wrong on that point; write the code and the tests, do not run them, and say they
  wait for CI.

## Markdown documentation

Do not add, run, or require automated checks of the repository's Markdown documentation, including its formatting, links, contents, and consistency with code. Review documentation changes by reading them. Test executable behavior, including Markdown input or output where the product supports it.
