# Worktree e copie, piano 2a: Analyze trova e mostra `Copies` — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Dopo Analyze, la sezione Developers ha una categoria nuova `Copies` con le copie e le cartelle col nome dei progetti di Analyze, ovunque siano sul PC, **solo da guardare** (senza caselle); la ricerca sta sotto i 60 s anche con migliaia di repository.

**Architecture:** `xiox-project` rende l'indice dei repository economico e limitato nel tempo, e fa usare all'analisi di ogni progetto le identità dell'indice invece di chiederle a git. `xiox-app::run_scan` conserva le sessioni lette e le radici dei repository dell'indice del disco. `xiox-core` aggiunge una fase dopo `run_scan` (`dev/relations.rs`) che costruisce l'indice, chiama `analyze_relations` solo per i progetti di Analyze, toglie i doppioni e manda il risultato con un messaggio nuovo; la vista aggiunge la categoria `Copies`. La pulizia è il piano 2b.

**Tech Stack:** Rust (`xiox-project`, `xiox-app`, `xiox-core`), TypeScript (`apps/desktop`), Sigrid 6.21.3 (`Badge` con `tone="danger"`), Verify su GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-11-28-developers-worktrees-copies-design.md` (sezioni 2, 3, 5, 7 e "I piani").

## Global Constraints

- Niente `cargo`, `tsc`, `vite build`, `npm install` su questa macchina; `npm test` sì. Il Rust lo prova Verify. Si lavora su `develop` nel checkout principale, senza worktree né altri rami (decisione del proprietario).
- **Nessuna cartella si esclude a priori** (decisione del proprietario). Una cartella `.git` senza file `HEAD` non è un repository (git lo dice da sé) e non costa chiamate a git.
- Al più **8 processi git alla volta**, con un pool di thread proprio (non quello globale di `rayon`). Tetto di tempo della costruzione dell'indice: **60 s**; oltre, l'indice resta parziale e Analyze lo dice in un avviso.
- Worktree, copie e cartelle col nome si cercano **solo per i progetti di Analyze** che sono la radice principale di un repository; gli altri repository danno solo la loro identità.
- Un errore o un `panic` della fase nuova non toglie nulla ad Analyze: diventa un avviso, `Projects` si vede come oggi.
- In questo piano `Copies` **non ha caselle**: nessuna voce si può spuntare né pulire. Niente cambia nella pulizia di oggi.
- Nella lista del desktop una cartella col nome che è un repository git non compare (filtro del desktop, spec §2).
- La pagina usa solo componenti di Sigrid; `imago-check` e `sigrid-check` puliti su Verify; testi in inglese.

## Review Focus

1. **Migliaia di repository rotti o di prova** (cartelle `.git` senza `HEAD`): nessuna chiamata a git, nessun gruppo. (Task 1, `a_git_folder_without_head_is_not_a_repository`.)
2. **Il tetto di tempo scatta** a metà: l'indice è parziale, nessun `panic`, e Analyze mostra l'avviso. (Task 1 `the_deadline_leaves_a_partial_index`; Task 4.)
3. **Un progetto di Analyze dentro `--only-root`** con una copia fuori dalla cartella: la copia non compare (Analyze guarda solo dentro). (Task 4.)
4. **Due progetti di Analyze che sono copie l'uno dell'altro** (`supads` e un suo clone sotto `D:\Projects`): una riga sola, sotto il più recente. (Task 4.)
5. **Un worktree collegato di un clone visto come copia altrove**: non compare in `Copies` (`keep_once` lo tiene come worktree e il piano 2a non mostra i worktree). (Task 4.)

---

### Task 1: Un indice dei repository economico e limitato nel tempo

**Files:**
- Modify: `crates/xiox-project/src/repo_index.rs`
- Test: `crates/xiox-project/src/tests/repo_index.rs`

**Interfaces:**
- Produces:
  - `pub fn build_within(roots: &[PathBuf], deadline: std::time::Instant) -> (RepoIndex, bool)`: come `build`, il `bool` è `true` se tutte le identità sono state calcolate prima di `deadline`; un repository non raggiunto in tempo non entra in `repos`. `build(roots)` diventa `build_within(roots, far future).0`.
  - `pub fn identity(&self, root: &Path) -> Option<&RepoIdentity>` (confronto con `path_key`).
- Regole nuove dentro `build_within`:
  - entra solo una cartella con `.git` **cartella** che contiene un file `HEAD` (`.git\HEAD`); nessuna chiamata a git per le altre;
  - `origin`: `xiox_git::origin_url` solo se `.git\config` contiene la riga `[remote "origin"]` (confronto senza maiuscole, spazi ignorati); altrimenti `None` senza chiamare git;
  - le identità si calcolano in un pool `rayon::ThreadPoolBuilder::new().num_threads(8)` costruito per la chiamata; ogni lavoro controlla `Instant::now() < deadline` prima di chiamare git.

- [ ] **Step 1: Test che falliscono**

```rust
#[test]
fn a_git_folder_without_head_is_not_a_repository() {
    let (_t, base) = tmp();
    let broken = base.join("broken");
    fs::create_dir_all(broken.join(".git").join("objects")).unwrap();
    let proj = repo(&base.join("proj"));
    let index = RepoIndex::build(&[broken, proj.clone()]);
    assert_eq!(index.repos.iter().map(|r| r.root.clone()).collect::<Vec<_>>(), vec![proj]);
}

#[test]
fn origin_is_read_only_when_the_config_names_one() {
    let (_t, base) = tmp();
    let a = repo(&base.join("a"));
    let b = clone(&a, &base.join("b"));
    let index = RepoIndex::build(&[a.clone(), b.clone()]);
    assert_eq!(index.identity(&a).unwrap().origin, None, "no [remote \"origin\"] in a's config");
    assert!(index.identity(&b).unwrap().origin.is_some(), "a clone's config names its origin");
}

#[test]
fn the_deadline_leaves_a_partial_index() {
    let (_t, base) = tmp();
    let a = repo(&base.join("a"));
    let (index, complete) = RepoIndex::build_within(&[a], std::time::Instant::now());
    assert!(!complete);
    assert!(index.repos.is_empty());
}
```

- [ ] **Step 2:** Implementa. **Step 3:** Commit `feat(project): the repository index skips folders git would refuse, asks for origin only when there is one, and stops at a deadline`.

### Task 2: L'analisi di un progetto prende le identità dall'indice

**Files:**
- Modify: `crates/xiox-project/src/lib.rs` (`struct Env`: campo nuovo), ogni costruzione di `Env` (`lib.rs` `with_real_env`, `analyze_project_in`, `analyze_project_without_sessions`; `clean/mod.rs` i due rami di `clean_impl`; `relations.rs`; l'helper `scan` di `tests/search.rs` e ogni altro `Env { .. }` dei test), `crates/xiox-project/src/search.rs` (`classify`, `verify_dirs`, `search`), `crates/xiox-project/src/relations.rs` (`RelationsInput`)
- Test: `crates/xiox-project/src/tests/relations.rs`

**Interfaces:**
- Consumes: `RepoIndex::identity` (Task 1).
- Produces:
  - `Env { .., pub identities: Option<&'a RepoIndex> }` (`None` dove non c'è un indice: riga di comando, `clean`).
  - `RelationsInput { .., pub index: Option<&'a RepoIndex> }`.
  - In `classify`, per il progetto e per un candidato presenti in `env.identities`: commit radice e `origin` dall'indice, **nessuna chiamata a git**; altrimenti come oggi. `has_own_work` si chiama come oggi, solo per le copie trovate.

- [ ] **Step 1: Test che fallisce**

```rust
#[test]
fn the_index_identity_wins_over_asking_git() {
    let w = world();
    // An index that says the copy is another repository: classify must believe it, not git.
    let mut index = RepoIndex::build(&[w.proj.clone(), w.copy.clone()]);
    index.repos.iter_mut().find(|r| r.root == w.copy).unwrap().root_commits = vec!["not-the-same".into()];
    index.repos.iter_mut().find(|r| r.root == w.copy).unwrap().origin = None;
    let input = RelationsInput { sessions: &[], sessions_failed: false, now_ms: env().now_ms, index: Some(&index) };
    let scan = analyze_relations(&w.proj, &[w.copy.clone()], &input).unwrap();
    assert!(!scan.items.iter().any(|i| i.category == Category::Copies && i.path.as_ref() == Some(&w.copy)), "{:?}", scan.items);
}
```

(`RepoIndex.repos` è già `pub`; il test modifica una copia locale dell'indice.)

- [ ] **Step 2:** Implementa. **Step 3:** Commit `feat(project): an analysis takes the identities from the repository index instead of asking git again`.

### Task 3: `run_scan` conserva sessioni e radici dei repository

**Files:**
- Modify: `crates/xiox-app/src/lib.rs` (`DevScan` riga ~143, `run_scan` righe ~424-517), `crates/xiox-model/src/lib.rs` (`Settings`), `crates/xiox-core/src/dev/mod.rs` (`only_root_settings`), i letterali `Settings { .. }` (`xiox-app/src/lib.rs:84`, `xiox-app/src/tests.rs:683`, `xiox-app/examples/smoke.rs:32`)
- Test: `crates/xiox-app/src/tests.rs`, `crates/xiox-core/src/dev/tests.rs` (`only_root_keeps_everything_in_memory`)

**Interfaces:**
- Produces: in `DevScan`:
  - `pub sessions: Vec<Preloaded>` (quelle di `load_sessions`, riga ~430);
  - `pub sessions_failed: bool` (un elenco che non ha restituito nulla e si è lamentato, come `xiox_project::session_health`);
  - `pub repo_roots: Vec<PathBuf>`: con l'indice del disco, le cartelle genitore di ogni `.git` che `index.find_dirs_named(&[".git"], &index_roots)` trova, calcolate **prima** di `drop(index)`; senza indice, vuoto.
  - `pub fn repo_roots_from(index: &dyn DirIndex, roots: &[PathBuf]) -> Vec<PathBuf>` (pura, ordinata per `path_key`, senza doppioni).
  - in `xiox_model::Settings`: `#[serde(skip)] pub only_root: Option<PathBuf>` (mai scritto in `pref.json`); `only_root_settings(s, dir)` lo imposta a `Some(dir)`; gli altri letterali `None`. Test in `only_root_keeps_everything_in_memory`: `s.only_root == Some(dir)`, e `serde_json::to_value(&s)` non ha la chiave `onlyRoot`.

- [ ] **Step 1: Test che fallisce**, con un `DirIndex` finto come quelli già nei test del file (cerca `impl DirIndex for`): due `.git` sotto `D:\a\x\.git` e `D:\b\.git` → `[D:\a\x, D:\b]`; un `.git` fuori dalle radici date non conta.
- [ ] **Step 2:** Implementa e riempi i tre campi in `run_scan`; `Default` di `DevScan` li lascia vuoti. Ogni costruzione letterale di `DevScan` nei test di `xiox-core` (cerca `DevScan {`) usa già `..Default::default()`; dove no, aggiungilo.
- [ ] **Step 3:** Commit `feat(app): Analyze keeps the sessions it read and the repositories the disk index found`.

### Task 4: La fase "worktree e copie" dopo Analyze

**Files:**
- Modify: `crates/xiox-core/Cargo.toml` (`xiox-project = { path = "../xiox-project" }`), `Cargo.lock` (voce `xiox-core`: aggiungi `"xiox-project"` in ordine alfabetico)
- Create: `crates/xiox-core/src/dev/relations.rs`
- Modify: `crates/xiox-core/src/dev/mod.rs` (`mod relations;`, `DevMsg`, `DevState`, `real_scan`, `set_scan`, il ramo che riceve i messaggi)
- Test: `crates/xiox-core/src/dev/relations.rs` (modulo `#[cfg(test)]`, repository veri in cartelle temporanee con `git` come i test di `xiox-project`)

**Interfaces:**
- Consumes: `DevScan.{sessions, sessions_failed, repo_roots}` (Task 3); `xiox_project::{RepoIndex, repositories_under, analyze_relations, RelationsInput, keep_once}`.
- Produces:
  - `pub struct Relations { pub scans: Vec<xiox_project::ProjectScan>, pub warnings: Vec<String>, pub complete: bool, pub elapsed_ms: u64 }` con `Default`.
  - `pub fn find_relations(scan: &DevScan, settings: &Settings, step: &dyn Fn(&str, f32)) -> Relations` (la modalità `--only-root` è `settings.only_root`, Task 3)
  - `DevMsg::Related(Relations)`, mandato da `real_scan` **prima** di `DevMsg::Scanned`; `DevState.relations: Option<Arc<Relations>>`, azzerato quando parte un Analyze, riempito da `Related`. I `DevWorkers` finti dei test non lo mandano: `Copies` resta vuoto.

Algoritmo di `find_relations` (l'ordine conta):
1. **Progetti di Analyze:** le radici dei `ProjectReport` di `scan.projects` con `git.is_repo` che sono la radice principale (non `is_linked_worktree`), senza doppioni per `path_key`.
2. **Repository da guardare:** `scan.repo_roots` ∪ le radici del punto 1 ∪, se `scan.repo_roots` è vuoto, `repositories_under` su: con `settings.only_root`, solo `[(only_root, 3)]`; altrimenti con `settings.all_drives` i dischi fissi (`xiox_disktree::fixed_drives()`, ognuno a profondità 3) e la home a profondità 3, senza `all_drives` le `settings.roots` e le cartelle padre dei progetti a profondità 1. Con `only_root`, togli ogni repository fuori da quella cartella.
3. `RepoIndex::build_within(&repos, Instant::now() + 60 s)`; `complete == false` → avviso `Worktrees and copies: the search stopped after 60 s; some copies may be missing.`
4. **Riferimenti:** per ogni gruppo dell'indice che contiene almeno un progetto di Analyze, il riferimento è il progetto di Analyze del gruppo con l'ultima attività (`last_activity_ms` del suo `ProjectReport`; a pari merito il primo per percorso). Un gruppo senza progetti di Analyze non si espande.
5. Per ogni progetto di Analyze, in un pool di 8 thread: `analyze_relations(root, &known, &input)` con `known` = gli altri membri del suo gruppo (vuoto se non ne ha), `input.index = Some(&index)`, `input.sessions = &scan.sessions`, `input.sessions_failed = scan.sessions_failed`, `input.now_ms = xiox_app::now_ms()`. Avanzamento: `step("Looking for worktrees and copies…", 0.9 + 0.1 * done / total)`.
6. `keep_once(&mut scans, &references)`; poi togli da ogni scansione le voci `Named` che sono un repository git (`<dir>\.git` esiste).
7. Ogni `Err` di `analyze_relations` e ogni `panic` della fase (`std::panic::catch_unwind`) diventano un avviso in `warnings`; la fase non fa mai fallire Analyze.

- [ ] **Step 1: Test che falliscono** (repository veri; un `DevScan` costruito a mano con un `ProjectReport` per progetto, `git.is_repo = true`):

```rust
#[test]
fn a_clone_of_an_analyze_project_is_a_copy_and_a_broken_git_folder_is_nothing() {
    // base/Projects/proj (repository, progetto di Analyze), base/elsewhere/copy (clone),
    // base/tmp/junk/.git/objects (rotto); scan.repo_roots = [copy, junk]
    let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
    let copies = items(&rel, Category::Copies);
    assert_eq!(copies, vec![copy.clone()]);
    assert!(rel.warnings.is_empty() && rel.complete);
}

#[test]
fn two_analyze_projects_that_are_copies_show_once_under_the_most_recent() {
    // proj (last_activity_ms 2) e il suo clone proj2 (last_activity_ms 1), tutti e due progetti di Analyze
    let rel = find_relations(&scan, &settings_walking_nothing(), &|_, _| {});
    let holders: Vec<_> = rel.scans.iter().filter(|s| s.items.iter().any(|i| i.category == Category::Copies)).map(|s| s.project.root.clone()).collect();
    assert_eq!(holders, vec![proj.clone()]);
    assert_eq!(items(&rel, Category::Copies), vec![proj2.clone()]);
}

#[test]
fn only_root_keeps_copies_outside_the_folder_out() {
    // only_root = base/Projects; il clone sta in base/elsewhere
    let settings = Settings { only_root: Some(base.join("Projects")), ..settings_walking_nothing() };
    let rel = find_relations(&scan, &settings, &|_, _| {});
    assert!(items(&rel, Category::Copies).is_empty());
}

#[test]
fn a_named_folder_that_is_a_repository_is_not_listed() {
    // base/Projects/proj-tools è un repository estraneo (primo commit diverso): niente in Named né in Copies
}
```

(`settings_walking_nothing()` = `Settings` con `all_drives: false`, `roots` vuoto, `scan_roots: false`; `items(rel, cat)` = i percorsi delle voci di quella categoria in tutte le scansioni. Il repository estraneo ha un primo commit suo: i repository di prova creati allo stesso modo condividono il primo commit.)

- [ ] **Step 2:** Implementa `relations.rs`, `DevMsg::Related`, `DevState.relations` e la chiamata in `real_scan` (dopo `run_scan`, prima di mandare `Scanned`).
- [ ] **Step 3:** Commit `feat(core): after Analyze, find the copies and named folders of its projects`.

### Task 5: La categoria `Copies` nella vista (solo da guardare)

**Files:**
- Modify: `crates/xiox-core/src/view.rs` (`DevCategory`, `LevelView`, `eligible`), `crates/xiox-core/src/dev/mod.rs` (`Section` e i suoi `match`: `name`, `confirm_title`, `confirm_text`, `clean_button`, `selection_text`, `selected_text`, `section_stats`, `section_action`, `empty_text`, `select_all`, `others_note`, `From<DevCategory>`, `toggle`), `crates/xiox-core/src/dev/view.rs` (`nav_view`, `rows`, `columns`, `subtitle`, `level_view`, `actions_view`)
- Test: `crates/xiox-core/src/dev/intent_tests.rs`

**Interfaces:**
- Consumes: `DevState.relations` (Task 4).
- Produces:
  - `Section::Copies`, `DevCategory::Copies` (JSON `"copies"`), nome `Copies`, terza voce della barra, prima di `Archived sessions`; `NavItem.bytes` = somma dei byte delle sue voci.
  - `LevelView::Danger` (JSON `"danger"`); `eligible` esclude anche `Danger`; `level_view` resta per `xiox_model::Level`, e una funzione `project_level_view(xiox_project::Level) -> LevelView` per le voci di `xiox-project`.
  - Righe: un'intestazione `h:copies:<root>` per ogni progetto che ha voci (nome del progetto, seconda riga il suo `origin` se c'è), poi una riga `c:<key>` per voce: nome = nome della cartella, seconda riga = percorso completo; `check: Check::None` (nessuna casella); colonne `Copy`, `State`, `Level`, `Size`.
  - `State`: `no own work` / `has own work` / `not checked` (da `Why::SameRepository.has_own_work`), `matched by name only` (`Why::NameOnly`); una voce bloccata mostra in `why` il primo `Block::reason` (riga grigia).
  - Nessuna azione di pulizia: in `Copies` il pulsante principale non c'è; `toggle`, `select_all` e `OpenConfirm` in `Copies` sono rifiutati con `Copies can be looked at for now; cleaning them comes in a later version.`
  - Lista vuota con analisi fatta: `No copies or folders named after your projects were found.`
  - `subtitle` di `Copies`: `Other copies of your repositories, and folders named after your projects. Look only: they are not cleaned from here yet.`

- [ ] **Step 1: Test che falliscono** in `intent_tests.rs` (relazioni finte costruite a mano in `DevState.relations`, nessun git):
  - `copies_are_listed_under_their_project_without_boxes`: intestazione e righe, `check == None`, colonne, `State` per i quattro casi, una riga `Danger` con il badge giusto;
  - `copies_cannot_be_ticked_or_cleaned_yet`: `toggle("c:..")`, `select_all(true)` e `open_confirm` in `Copies` → errore con il testo sopra;
  - `the_copies_nav_item_sums_its_items`;
  - `eligible_never_takes_a_danger_row` (in `view.rs`).
  - Aggiorna i test che contano le voci della barra o le categorie (il rapporto: `intent_tests.rs` :831, :1126, :1189, :1229, :1304, :1362; `view.rs` :743).
- [ ] **Step 2:** Implementa. **Step 3:** Commit `feat(core): the Copies category of Developers, to look at`.

### Task 6: La pagina e le fixture

**Files:**
- Modify: `apps/desktop/src/types.ts` (`LevelView` + `'danger'`, `select.category` + `'copies'`), `apps/desktop/src/intents.ts` (`selectIntent`), `apps/desktop/src/screens/list.tsx` (`Level`: `danger` → `Badge tone="danger"`), `apps/desktop/src/mockmodel.ts` (`DEV_CATEGORIES`, `ANALYZED`), `apps/desktop/src-tauri/src/fake.rs` (`DEV_CATEGORIES: [&str; 4]`, `analyzed()`, `STATES`), `apps/desktop/fixtures/views.json` (voce `Copies` nella barra di tutti i 10 stati Developers; uno stato nuovo `copies` con due intestazioni e quattro righe, una `danger`, una bloccata), i test che elencano stati o categorie (`mockmodel.test.ts:15`, `intents.test.ts:81`, `mockrules.test.ts`, `fake.rs:614`, `intent_tests.rs:1362`, `smoke.mjs:283`)
- Test: `apps/desktop/tests/intents.test.ts`, `apps/desktop/tests/mockmodel.test.ts`

- [ ] **Step 1: Test che falliscono:** `selectIntent('developers', 'copies')` → `{ kind: 'select', category: 'copies' }`; nel modello finto, `select copies` da `projects` porta allo stato `copies`; `npm test` → FAIL.
- [ ] **Step 2:** Implementa; `npm test` → PASS. Il test di deriva (`drift.rs`) confronta le voci della barra di ogni stato con la vista vera: aggiorna le fixture insieme al Task 5.
- [ ] **Step 3:** Commit `feat(desktop): the Copies category in the page, the danger badge`; push; Verify verde (`imago-check`, `sigrid-check`, fumo a 4 larghezze).

### Task 7: Guida, tempo misurato, prova sulla finestra

**Files:**
- Modify: `docs/xiox-desktop.md` (capitolo Developers: la categoria `Copies`, cosa vuol dire ogni `State`, che per ora si guarda e non si pulisce; l'avviso del tetto di 60 s)

- [ ] **Step 1:** Guida. Commit `docs(desktop): the Copies category`; push; Verify verde.
- [ ] **Step 2 (proprietario):** `gh run download` del programma di debug, `mukade.exe` accanto, Analyze in Developers: quanto è durato Analyze rispetto a oggi (lo dice la riga di stato), e `supads-work-0.3.5` e `-build` in `Copies` sotto `supads`.

---

## Piano 2b (un paragrafo; si scrive dopo il 2a)

**Pulizia di `Copies`.** Caselle sulle righe non bloccate; una conferma che elenca le voci e chiede una casella **per ogni voce `danger`** (`Confirm` con lo stato per chiave, intent `setDanger { key, on }`, `DialogView` con un campo nuovo, in tutte e 4 le fixture di dialogo); pulizia con `select` (`include` per percorso, `confirm_danger` per le voci confermate) e `clean` per ogni scansione, in un lavoro con avanzamento per voce; resoconto da `CleanOutcome` (byte liberati, saltate, fallite); regola dei 30 minuti sull'ora della scansione di relazioni; e la decisione su `Deletion = Permanently` contro le voci `danger`, che vanno solo nel Cestino (`SelectError::DangerPermanent`). Da decidere con il proprietario guardando la finestra del 2a.

**Costruito (2026-12-19, `crates/xiox-core/src/dev/copies.rs`), più stretto del paragrafo sopra.** Il proprietario, guardando la finestra, ha chiesto di poter selezionare e cancellare le copie. Si spuntano solo i cloni (`Category::Copies`) al livello `Caution` e non bloccati, uno per uno (intestazioni senza casella, `All` rifiutato). Nessuna voce `danger` si conferma dalla finestra, quindi niente `setDanger` né campo nuovo nel dialogo: una copia `danger` o senza git resta senza casella e dice perché sotto il nome. Motivo per le cartelle senza git: `clean` le ricontrolla con una nuova analisi che le trova solo per nome, non per contenuto, quindi le salterebbe sempre. La conferma usa `select` con `include` per percorso e `confirm_danger` vuoto, rifiuta una scelta con `pending` non vuoto, mostra un avviso da leggere per ogni copia (mai «Don't ask again») e il Cestino troppo piccolo (`Permanently` rifà `select` in modo definitivo). Vale la regola dei 30 minuti di `accept_confirm`. Il lavoro chiama `xiox_project::clean` per ogni scansione (`Annulla` ferma prima del progetto successivo) e il resoconto viene da `CleanOutcome`. Le cartelle `danger` e quelle senza git restano alla riga di comando.
