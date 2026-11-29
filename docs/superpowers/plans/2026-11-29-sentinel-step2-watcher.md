# Sentinella, passo 2: osservatore, notifiche, avvisi recenti

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans (inline, nativo, nel
> checkout principale su `develop`, nessun worktree o altro ramo). Steps use checkbox syntax.

**Goal:** con `Watch for growth` acceso la sentinella avvisa quando un disco si riempie o un progetto
cresce, e la finestra mostra gli ultimi avvisi.

**Architecture:** un thread di lavoro nella sentinella esegue un lavoro alla volta (dischi, scoperta
dei progetti, controllo di un progetto); scoperta e controllo girano in un processo figlio
(`--discover`, `--check`), così la memoria torna indietro. Le decisioni sono pure, in
`xiox_sentinel`. La sentinella è l'unica a scrivere `sentinel.json`; la finestra lo legge come testo
da mostrare.

**Spec:** `docs/superpowers/specs/2026-11-29-sentinel-tray-observer-autoclean-design.md` (§3).
Passo 1 provato sulla macchina vera il 2026-11-29.

## Global Constraints

- `Watch for growth`: spento di fabbrica, disabilitato se `Keep Xiox in the tray` è spento.
- Dischi fissi ogni 5 minuti: avviso se libero < minore tra 10% e 20 GB (riarmo quando torna sopra);
  avviso se l'occupato cresce di ≥ 10 GB in 24 ore (poi serve altra crescita).
- Progetti usati negli ultimi 7 giorni (sessione o commit), tra le cartelle delle sessioni e quelle
  aggiuntive di Developers se la loro ricerca è accesa; mai una ricerca sui dischi.
- Un controllo alla volta, ≥ 5 minuti tra due, ogni progetto al massimo una volta l'ora, priorità
  sotto il normale; scoperta al massimo una volta l'ora.
- Soglie del nucleo `xiox-observer`: 2 GiB, 3 worktree nuovi. Analisi con `drives: false`,
  `admin: false`, `history: false`, senza leggere sessioni.
- Dopo un avviso la fotografia di partenza si aggiorna. Ultimi 50 avvisi.
- Menu della tray: `Open Xiox`, `Pause watching` (fino al prossimo avvio), `Quit`.
- Nessuna crate nuova da scaricare; niente cargo in locale; testi dell'interfaccia in inglese; solo
  componenti di Sigrid.
- La scoperta parte non prima di 5 minuti dall'avvio della sentinella (all'accesso la cache è fredda).
- Costo di un controllo (stima, da misurare): senza indice, due chiamate a git per ogni repository
  accanto al progetto (con 62 in `D:\Projects`, circa 124 chiamate, qualche secondo).
- Ogni figlio sta in un job di Windows che muore con la sentinella (git e mukade compresi): nessun
  processo orfano, nessun file tenuto aperto dopo `Quit`.
- Una misura parziale di un elemento già in fotografia non si confronta; di un elemento nuovo conta
  come limite inferiore ma non si salva.
- Una modifica degli interruttori dalla pagina parte sempre dai valori attuali (un campo mancante
  tornerebbe al valore di fabbrica).
- Solo nelle build di debug: `XIOX_SENTINEL_LOW_FREE_GB` sostituisce la soglia dei dischi, per
  provare le notifiche.

## Review Focus

1. `Watch for growth` spento o in pausa: nessun lavoro parte.
2. PC sospeso per ore: alla ripresa un lavoro per volta, nessuna raffica.
3. `sentinel.json` rotto: si riparte da zero, la finestra non mostra avvisi, niente cade.
4. Progetto cancellato o spostato: nessun avviso, esce dall'elenco.
5. Controllo che fallisce o supera il tempo: la fotografia resta, il giro continua.

## Task 1: impostazioni, avvisi

**Produces:** `SentinelSettings.watch: bool` (default false);
`xiox_model::Alert { at_ms: i64, title: String, text: String }` (camelCase);
`xiox_app::tray::{STATE_FILE = "sentinel.json", recent_alerts(dir: &Path) -> Vec<Alert>}`: i più
recenti per primi, al massimo 50, `title` ≤ 100 e `text` ≤ 300 caratteri; file mancante o rotto →
vuoto.

- [ ] Test: `watching_is_off_by_default`; `recent_alerts_are_capped_and_newest_first`;
  `a_broken_state_file_has_no_alerts`.

## Task 2: la fotografia salvata nel nucleo

**Produces:** in `xiox-observer`: `pub type Baseline = BTreeMap<String, Option<u64>>`;
`Observer::resume(baseline: &Baseline, scan, params, now_ms, partial) -> (Observer, Vec<Event>)`;
`kept_baseline(&self) -> Baseline` (quella di partenza, con le prime misure);
`current_baseline(&self) -> Baseline` (gli elementi di ora; chi non è stato misurato tiene il valore
di partenza). `-p xiox-observer` nei test di Verify.

- [ ] Test: `growth_since_a_saved_baseline_raises_once`;
  `resuming_from_the_current_baseline_raises_nothing`; `four_new_worktrees_raise`;
  `an_unmeasured_item_keeps_its_saved_size`.

## Task 3: le decisioni della sentinella

**Files:** `crates/xiox-sentinel/src/{disks.rs, state.rs, schedule.rs, check.rs, lib.rs}`.
**Produces:**
- `disks::{DiskSample { letter: char, total: u64, free: u64 }, DiskState, check(&mut DiskState, &DiskSample, now_ms) -> Vec<Alert>}`.
- `state::State { disks_at, discovered_at, checked_at: i64, disks: BTreeMap<char, DiskState>, projects: BTreeMap<String, Project { path, at_ms, baseline: Option<Baseline> }>, candidates: Vec<PathBuf>, alerts: Vec<Alert> }`;
  `State::load(path)` (qualunque errore → vuoto), `save(path)` (accanto e rinomina), `push(alerts)` (50),
  `set_candidates(list)` (toglie i progetti non più candidati).
- `schedule::{Job { Disks, Discover, Check(PathBuf) }, next(&State, now_ms) -> Option<Job>}`; un
  orologio tornato indietro conta come scaduto.
- `check::{Outcome { baseline: Baseline, growth: Option<u64>, worktrees: Option<u64> }, evaluate(saved: Option<&Baseline>, scan, partial, now_ms) -> Outcome, alerts(project_name, &Outcome, now_ms) -> Vec<Alert>}`.

- [ ] Test: dischi (soglia minore tra 10% e 20 GB; una volta; riarmo; +10 GB in 24 h e poi altri 10;
  il primo campione non avvisa); coda (dischi ogni 5 min; scoperta ogni ora; ≥ 5 min tra controlli;
  mai controllato prima, poi il più vecchio; non due volte nella stessa ora; orologio indietro);
  stato (rotto → vuoto; giro completo; 50 avvisi; candidato sparito → progetto tolto);
  controllo (primo giro senza avvisi; crescita → avviso e fotografia nuova; senza crescita →
  fotografia tenuta).

## Task 4: lavori, notifiche, menu

**Files:** `crates/xiox-sentinel/src/{main.rs, jobs.rs, win.rs}`, `Cargo.toml` (+ `xiox-observer`,
`xiox-project`, `xiox-git`, `xiox-disktree`, `serde`, `serde_json`), `Cargo.lock`;
`crates/xiox-git/src/lib.rs` (`pub fn last_commit_ms(root) -> Option<i64>`).

- `--discover`: stampa in JSON le cartelle da sorvegliare. `--check <root>`: legge da stdin la
  fotografia, analizza, misura (al massimo 200.000 voci e 10 s per cartella, 60 s in tutto), stampa
  l'`Outcome`. Entrambi prima della guardia dell'istanza unica.
- Thread di lavoro: ogni 10 s, se `watch` e non in pausa, `schedule::next`; figlio con
  `CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS`, ucciso dopo 10 minuti; solo il thread scrive lo
  stato; avvisi nuovi → messaggio alla finestra nascosta.
- Notifica con `Shell_NotifyIconW` (`NIF_INFO`), più avvisi in un riepilogo; clic
  (`NIN_BALLOONUSERCLICK`) → apri. Menu con `Pause watching` (spuntato quando in pausa).

- [ ] Test: `candidates_are_repositories_used_in_the_last_week` (cartelle temporanee e attività
  date), `the_summary_of_many_alerts_fits_a_notification`, `a_dropped_job_ends_its_child` (Windows).

## Task 5: finestra e pagina

`SentinelView` + `watch: bool`, `alerts: Vec<Alert>`; interruttore `Watch for growth` ("Notifies you
when a disk fills up or a project you use grows.") e, se ce ne sono, l'elenco `Recent alerts` in
`Settings` → `Sentinel`. Fixture, mock, finto backend, test di fumo.

- [ ] `npm test` (mock: `watch` si cambia, gli avvisi restano); fumo: lo switch manda `sentinel_set`
  con `watch: true` e l'elenco è visibile.

## Task 6: guida

`docs/xiox-desktop.md`: cosa sorveglia, con che frequenza, dove sta lo stato.

## Da provare sulla macchina vera

0. Avviare `xiox-sentinel.exe` da una shell senza diritti con `XIOX_SENTINEL_LOW_FREE_GB=100000`:
   ogni disco risulta pieno al primo giro.
1. La notifica compare (eseguibile non firmato).
2. Memoria e CPU della sentinella dopo un'ora con `Watch for growth` acceso.
3. Il clic sulla notifica apre Xiox.
