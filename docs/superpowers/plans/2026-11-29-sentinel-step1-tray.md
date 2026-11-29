# Sentinella, passo 1: tray e avvio con Windows

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans (inline, scelta del
> proprietario: nativo, nel checkout principale su `develop`, nessun worktree o altro ramo).
> Steps use checkbox (`- [ ]`) syntax.

**Goal:** chiusa la finestra resta l'icona di Xiox nell'area di notifica, da lì si riapre, e può
partire con Windows senza richiesta di amministratore.

**Architecture:** un nuovo eseguibile `xiox-sentinel.exe` (crate `crates/xiox-sentinel`, solo
`windows-sys` e `winreg`, già nel lock) tiene l'icona. La finestra lo avvia senza diritti passando da
`explorer.exe`. Un file, uno scrittore: la finestra scrive la sezione `sentinel` di `pref.json`, la
sentinella la legge e scrive la voce `Run`.

**Spec:** `docs/superpowers/specs/2026-11-29-sentinel-tray-observer-autoclean-design.md` (passo 1).

## Global Constraints

- La sentinella **non gira mai elevata**: con token `TokenElevationTypeFull` esce subito.
- Nessuna crate nuova da scaricare. Nessun cargo in locale: i test Rust girano solo su Verify.
- Interruttori e testi: `Keep Xiox in the tray` (acceso di fabbrica), `Start with Windows` (spento,
  disabilitato se il primo è spento). `Watch for growth` e `Clean automatically` non si mostrano
  finché non esistono.
- Menu della tray: `Open Xiox`, `Quit` (`Pause watching` arriva con il passo 2).
- `--only-root` e la finestra su fixture non avviano, non segnalano e non scrivono nulla della
  sentinella.
- Solo componenti di Sigrid nella pagina; testi dell'interfaccia in inglese.
- Scelta rispetto alla spec: la sentinella è avviata dalla finestra via `explorer.exe` (non è il punto
  d'ingresso), così valgono anche l'avvio diretto di `xiox-ui.exe`, la copia portabile e i
  collegamenti già fissati. Se sulla macchina vera la sentinella non risulta senza diritti, esce da
  sola (errore visibile, nessun rischio) e si passa al punto d'ingresso.

## Review Focus

1. Chiudere la finestra con la sentinella già attiva: una sola icona, nessuna seconda sentinella.
2. `--only-root` o fixture: la sentinella non è toccata.
3. `Keep Xiox in the tray` spento con `Start with Windows` acceso: voce `Run` tolta, sentinella chiusa.
4. `pref.json` rotto: la sentinella e la finestra usano i valori di fabbrica senza cadere.
5. Sentinella avviata elevata per errore: esce.

## File

| File | Responsabilità |
|---|---|
| `crates/xiox-model/src/lib.rs` | `SentinelSettings` |
| `crates/xiox-app/src/prefs.rs`, `src/tray.rs` | sezione `sentinel`; nomi condivisi tra finestra e sentinella |
| `crates/xiox-sentinel/` | decisioni pure (`lib.rs`), processo Windows (`main.rs`, `win.rs`) |
| `apps/desktop/src-tauri/src/sentinel.rs` | avvio della sentinella, ascolto di "mostrati", comandi |
| `apps/desktop/src/…` | sezione `Sentinel` in Settings |
| `.github/…`, `build-release.bat`, `docs/` | build, test, installer, guida |

### Task 1: impostazioni e nomi condivisi

**Interfaces (Produces):**
- `xiox_model::SentinelSettings { pub in_tray: bool, pub start_with_windows: bool }`, `Copy`,
  serde camelCase con `default`; `Default` = `{true, false}`;
  `pub fn starts_with_windows(self) -> bool` (`in_tray && start_with_windows`).
- `xiox_app::prefs::SENTINEL = "sentinel"` (in `SECTIONS`);
  `xiox_app::tray::{load(store: &Store) -> SentinelSettings, save(store: &Store, s: SentinelSettings) -> Result<(), String>}`.
- `xiox_app::tray::Names { pub mutex: String, pub raise: String, pub class: String }`,
  `pub fn names(program_dir: &Path) -> Names`: `Local\xiox-sentinel-<h>`, `Local\xiox-raise-<h>`,
  `XioxSentinel-<h>`, `<h>` = FNV-1a 64 di `path_key(program_dir)` in esadecimale (stabile tra
  compilatori: `DefaultHasher` non lo è).
- `xiox_app::tray::SENTINEL_EXE = "xiox-sentinel.exe"`, `WINDOW_EXE = "xiox-ui.exe"`.

- [ ] Test (`crates/xiox-app/src/tray.rs`):
  - `defaults_keep_the_tray_and_do_not_start_with_windows`: store senza file → `{true,false}`.
  - `start_with_windows_needs_the_tray`: `{false,true}.starts_with_windows() == false`.
  - `a_broken_file_gives_the_defaults`: `pref.json` = `"{nonsense"` → default.
  - `saving_keeps_the_other_sections`: scritta `cleanup`, poi `save` → `cleanup` ancora lì, `load` uguale.
  - `names_are_stable_and_per_folder`: `names(r"C:\A") == names(r"c:\a\")`, diversi da `names(r"C:\B")`,
    e l'hash di `c:\a` è un valore fisso scritto nel test.
- [ ] Implementare; commit `feat(app): the sentinel's settings and shared names`.

### Task 2: il programma sentinella

**Files:** `crates/xiox-sentinel/{Cargo.toml, src/lib.rs, src/main.rs, src/win.rs}`; `Cargo.lock`
(voce del pacchetto, versione `0.5.3`); `.github/release.json` (`files` e `crates`).

**Interfaces (Consumes):** Task 1. **Produces:**
- `xiox_sentinel::Elevation { Default, Full, Limited }`, `pub fn may_run(e: Elevation) -> bool`
  (falso solo per `Full`).
- `pub fn run_value(s: SentinelSettings, exe: &Path) -> Option<String>`: `Some("\"<exe>\"")` se
  `s.starts_with_windows()`.
- Righe di comando: nessun argomento = gira; `--quit` = chiede alla sentinella di questa cartella di
  chiudersi e aspetta al massimo 10 s.

- [ ] Test (`lib.rs`): `a_full_token_may_not_run` (`Full` falso, `Default`/`Limited` veri);
  `run_value_quotes_the_path_and_follows_the_switches` (`{true,true}` → `Some(r#""C:\x\xiox-sentinel.exe""#)`;
  `{false,true}` e `{true,false}` → `None`).
- [ ] `lib.rs`: le due funzioni.
- [ ] `main.rs` (`#![windows_subsystem = "windows"]`, niente manifest: un exe a 64 bit senza manifest
  gira "as invoker"): `--quit`; guardia `may_run(win::elevation())`; mutex `names.mutex` (esiste già →
  esce); se `!load().in_tray` toglie la voce `Run` ed esce; altrimenti `win::run`.
- [ ] `win.rs`:
  - finestra nascosta **di primo livello** (classe `names.class`): riceve `WM_QUERYENDSESSION` (1) e
    `WM_ENDSESSION`/`WM_CLOSE` (chiude), così installer e arresto di Windows la fermano;
  - `Shell_NotifyIconW`, icona estratta da `xiox-ui.exe` accanto (`ExtractIconExW`, altrimenti
    `IDI_APPLICATION`), tooltip `Xiox`; rimessa su `TaskbarCreated`; tolta alla chiusura;
  - clic sinistro o doppio: `open`; clic destro: menu `Open Xiox`, `Quit`;
  - timer di 5 s: rilegge le impostazioni; `!in_tray` → toglie `Run` e chiude; altrimenti allinea
    `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, valore `Xiox`, a `run_value`;
  - evento `names.raise` creato qui (auto-reset). `open`: se un processo con immagine
    `<cartella>\xiox-ui.exe` esiste → `AllowSetForegroundWindow`, `SetEvent`; dopo 1,5 s (in un thread)
    se l'evento è ancora segnalato (nessuno l'ha consumato) → `ResetEvent` e avvia `xiox-ui.exe`.
    Se non esiste → `ShellExecuteW(xiox-ui.exe)` (Windows chiede la conferma).
- [ ] Commit `feat(sentinel): the tray icon, open, quit and start with Windows`.

### Task 3: la finestra

**Files:** `apps/desktop/src-tauri/src/{sentinel.rs, main.rs, commands.rs, backend.rs, real.rs,
fake.rs}`, `Cargo.toml` (+ `windows-sys`), `Cargo.lock`; `crates/xiox-core/src/view.rs`.

**Interfaces (Consumes):** Task 1. **Produces:**
- `xiox_core::view::SentinelView { available: bool, in_tray: bool, start_with_windows: bool }`
  (camelCase).
- Comandi `sentinel() -> SentinelView` e `sentinel_set(settings: SentinelSettings) -> SentinelView`.
- `sentinel::enabled(fake: bool, only_root: bool) -> bool` (`!fake && !only_root`).
- `sentinel::ensure_running(dir)`: se `in_tray`, il mutex non esiste e `xiox-sentinel.exe` è accanto →
  `explorer.exe <percorso>`.
- `sentinel::listen(app_handle, names)`: thread che apre `names.raise` (riprova ogni 2 s finché non
  c'è), aspetta, chiama `imago_shell::show_main`.

- [ ] Test (`sentinel.rs`): `only_the_real_window_deals_with_the_sentinel` (le quattro combinazioni).
- [ ] Test (`fake.rs`, dentro il giro delle fixture): la fixture ha `sentinel` con `available: true`,
  `inTray: true`, `startWithWindows: false`, e `sentinel_set` cambia solo il finto.
- [ ] Implementare: `ensure_running` all'avvio e su `WindowEvent::CloseRequested` (senza impedire la
  chiusura); dopo `sentinel_set`; finestra non `enabled` → `available: false` e `sentinel_set` non
  scrive.
- [ ] Commit `feat(desktop): closing the window leaves the sentinel in the tray`.

### Task 4: Settings → Sentinel

**Files:** `apps/desktop/src/{types.ts, api.ts, controller.ts, mock.ts, screens/settings.tsx,
screens/xiox.tsx}`, `apps/desktop/fixtures/views.json`, `apps/desktop/tests/{smoke.mjs,
mockmodel.test.ts}`.

**Interfaces (Consumes):** Task 3: `SentinelView`, `sentinel`, `sentinel_set { settings }`.

- [ ] Test (`tests/mock.test.ts` o dove si prova `answer`): `sentinel_set` con
  `{inTray: false, startWithWindows: true}` risponde con quei valori; `sentinel` li ripete.
- [ ] Test (fumo, blocco Settings): c'è lo switch `Start with Windows`; il clic manda `sentinel_set` con
  `settings.startWithWindows === true`; spento `Keep Xiox in the tray`, `Start with Windows` è
  disabilitato.
- [ ] Sezione `Sentinel` (solo se `available`), due `SettingRow` con `Switch`:
  - `Keep Xiox in the tray`: "Closing the window leaves an icon by the clock; open Xiox again from there."
  - `Start with Windows`: "The icon appears when you sign in. No administrator prompt until you open the window."
- [ ] `npm test` (permesso in locale). Commit `feat(desktop): the sentinel's switches in Settings`.

### Task 5: build, test, installer, guida

- [ ] `.github/workflows/verify.yml`: `-p xiox-sentinel` nei test; nel job della finestra compilare
  anche la sentinella e metterla nell'artefatto `xiox-ui`; una seconda build con
  `XIOX_UI_ADMIN=1` come artefatto `xiox-ui-admin` (serve a provare le cose che dipendono
  dall'elevazione).
- [ ] `apps/desktop/src-tauri/build.rs`: manifest amministratore se release **o** `XIOX_UI_ADMIN`
  (`rerun-if-env-changed`).
- [ ] `build-release.bat`: `-p xiox-sentinel` nella build, copia in `release\`, `/DSentinel=` a ISCC.
- [ ] `.github/scripts/installer.iss`, dentro `#ifdef Sentinel`: in disinstallazione
  `<Sentinel> --quit` e rimozione del valore `Run` `{#App}`. Il file è uguale in quattro app: da
  riportare nelle altre (inerte senza `/DSentinel`), non lo tocco io.
- [ ] `docs/xiox-desktop.md`: paragrafo sulla tray.
- [ ] Commit `build: ship the sentinel; docs`.

## Da provare sulla macchina vera (artefatto `xiox-ui-admin`)

1. Chiusa la finestra, compare un'icona sola; nessun processo elevato di Xiox resta.
2. `Open Xiox` dalla tray: una sola richiesta di conferma. Con la finestra aperta: nessuna.
3. `Start with Windows` acceso: la voce `Run` c'è; spento il primo interruttore: sparisce.
4. La sentinella non è elevata (colonna "Con privilegi elevati" di Gestione attività: No).
5. Se dopo la chiusura non compare l'icona: avviare `xiox-sentinel.exe` da una shell senza diritti. Se
   compare, è il passaggio da Explorer a non funzionare (ripiego: la sentinella come punto d'ingresso).
6. La richiesta di conferma aperta dalla tray prende il primo piano, e la finestra già aperta viene
   davanti (non lampeggia soltanto).

## Da provare alla prima release

- La disinstallazione chiude la sentinella e toglie la voce `Run`.
- Un aggiornamento con Xiox aperto non chiede il riavvio per file in uso.
- La copia portabile scaricata: a ogni avvio della sentinella Windows può mostrare l'avviso di
  sicurezza finché lo zip non è sbloccato.
- `installer.iss` va riportato uguale in Shinatama, Mukade e Muro.
