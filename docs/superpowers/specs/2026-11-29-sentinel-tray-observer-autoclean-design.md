# La sentinella di Xiox: tray, osservatore e pulizia automatica

Data: 2026-11-29. Stato: rivisto da un lettore nuovo, in attesa dell'approvazione del proprietario.
Dimensione: progetto.

## Cosa vuole il proprietario

Parole sue: "alla chiusura si riduce in tray icon"; "che sia possibile attivare la modalità
osservatore, come fa in un certo senso Shinatama"; "che mi avvisa al crescere di spazio occupato";
"con possibilità di autocleaning ogni tot", "solo per cleanup, non per projects"; "projects avvisa e
basta". Scelte fatte: parte anche con Windows; architettura A (sentinella senza diritti di
amministratore); osserva sia lo spazio libero dei dischi sia i progetti.

Perché (lettura di Claude): accorgersi che il disco si riempie senza dover aprire Xiox, e tenere
pulita la parte sicura senza pensarci.

## Obiettivi, non obiettivi, fallimenti

Obiettivi:

1. Chiusa la finestra, Xiox resta nell'area di notifica e da lì si riapre.
2. Può partire con Windows senza alcuna richiesta di amministratore.
3. Un osservatore, attivabile, avvisa quando lo spazio occupato cresce: dischi e progetti.
4. Una pulizia periodica, attivabile, di voci di Cleanup scelte apposta.

Non obiettivi:

- Nessuna rimozione automatica in Developers (build, worktree, copie, sessioni): solo avvisi.
- Nessun servizio di Windows e nessuna attività pianificata con diritti di amministratore.
- Le voci di Cleanup che richiedono l'amministratore non si puliscono da sole.
- Nessun elenco "cosa è comparso e quale sessione l'ha creato" (lo ha Shinatama): la notifica dice
  cosa è cresciuto e di quanto, la finestra elenca gli ultimi avvisi.
- `xiox observe` della riga di comando non cambia.

Sono fallimenti anche se tutto "funziona":

- il PC rallenta o la memoria si riempie per colpa della sentinella;
- viene cancellato qualcosa che il proprietario non ha scelto per l'automatico;
- un programma senza diritti riesce ad averli, tramite Xiox, senza conferma;
- la stessa cosa viene notificata più volte.

## Vincoli trovati

- Xiox chiede l'amministratore all'avvio (`requireAdministrator` in `xiox-ui.manifest`).
- L'installazione è in una cartella che l'utente può modificare (`installer.iss`:
  `PrivilegesRequired=lowest`; su questo PC `D:\Software\Xiox` ha `Authenticated Users: Modify`):
  un avvio elevato senza conferma da lì sarebbe una falla.
- Microsoft non supporta le notifiche dalle app elevate.
- Cleanup cancella **per sempre** (solo la voce `Recycle Bin` svuota il Cestino).
- La CI compila con `--locked` e qui non si compila: nessuna dipendenza nuova da scaricare.
  `tray-icon` 0.25.1, `muda` e `windows-sys` sono già in `Cargo.lock`.
- La specifica dell'osservatore (`2026-11-13-project-observer-mcp-design.md`) esclude avvio con
  Windows, tray, notifiche e scoperta dei progetti. Resta vera per `xiox observe`: la sentinella è
  un componente nuovo, chiesto dal proprietario, che riusa il nucleo `xiox-observer`.
- Un solo look: il menu della tray è quello di Windows; ogni cosa disegnata nella finestra è un
  componente di Sigrid.

## Approcci

- **A. Sentinella senza diritti di amministratore (scelta dal proprietario).** Un piccolo programma
  senza finestra resta acceso; la finestra si apre da lì e chiede la conferma come oggi. Limite: le
  voci da amministratore non si puliscono da sole.
- **B. Tutto Xiox elevato all'accesso (attività pianificata).** Pulirebbe tutto, ma va spostato in
  `Program Files` (installer e dati), le notifiche non sono supportate e resterebbe sempre acceso un
  processo elevato con una pagina web dentro.
- **C. Sentinella più un servizio di Windows.** Completo e sicuro, ma è il lavoro più grande e
  richiede comunque `Program Files`.

## Disegno

Quanto segue sono scelte di Claude, tranne dove è scritto che le ha fatte il proprietario.

### 1. La sentinella

- Un eseguibile nuovo, `xiox-sentinel.exe`, in Rust, senza WebView, manifest `asInvoker`, costruito
  da `build-release.bat` e installato accanto a `xiox-ui.exe`. Una istanza per utente e cartella.
- **Non gira mai elevata** (se UAC è attivo e si trova elevata, esce). La finestra non la avvia mai
  come proprio figlio, perché erediterebbe i diritti: o la avvia attraverso la shell di Explorer, o è
  la sentinella il punto d'ingresso. La scelta è di chi costruisce.
- Icona nell'area di notifica. Clic: apre Xiox. Menu: `Open Xiox`, `Pause watching` (fino al
  prossimo avvio), `Quit`.
- `Open Xiox` porta davanti la finestra già aperta **senza una seconda richiesta di conferma**;
  altrimenti avvia `xiox-ui.exe` (Windows chiede la conferma, come oggi).
- Aggiornamento e disinstallazione: la sentinella esce quando l'installer o Windows lo chiedono; la
  disinstallazione toglie la voce di avvio. `installer.iss` è condiviso da quattro app: ogni modifica
  è condizionata e va portata uguale nelle altre.
- Non va in Imago: Imago è il guscio della finestra Tauri, la sentinella non ha né finestra né Tauri.
  Se un'altra app vorrà una sentinella, si estrae allora.

### 2. Impostazioni (Settings → Sentinel)

Un interruttore principale e tre che dipendono da lui. La sentinella esiste solo se il principale è
acceso, e quando gira ha sempre la sua icona (quindi `Quit`): nessun processo invisibile.

| Interruttore | Di fabbrica | Effetto |
|---|---|---|
| `Keep Xiox in the tray` (principale) | acceso | chiusa la finestra, il suo processo termina e resta l'icona |
| `Start with Windows` | spento | voce `HKCU\...\Run` della sentinella, nessuna conferma |
| `Watch for growth` | spento | l'osservatore |
| `Clean automatically` | spento | la pulizia periodica |

Spento il principale, chiudere la finestra chiude Xiox, gli altri tre sono disabilitati, la voce di
avvio si toglie e la sentinella termina. Chiudere la finestra durante un'analisi o una pulizia segue
le regole di oggi (la sentinella non cambia nulla del lavoro in corso).

### 3. Osservatore

**Dischi** (fissi locali), ogni 5 minuti, solo lo spazio libero:

- avviso quando il libero scende sotto il minore tra 10% del disco e 20 GB;
- avviso quando l'occupato cresce di almeno 10 GB in 24 ore.

**Progetti.** I candidati sono quelli che Developers conosce senza cercare sui dischi: le cartelle
delle sessioni degli agenti, più le cartelle aggiuntive di Developers se la loro ricerca è accesa. Un
repository su cui si lavora solo a mano, fuori da quelle cartelle, non è sorvegliato. Tra i candidati
si sorvegliano quelli usati negli ultimi 7 giorni (sessione o ultimo commit):

- una sola analisi alla volta, almeno 5 minuti tra due analisi, ogni progetto al massimo una volta
  l'ora, priorità bassa; la memoria di un'analisi si restituisce alla fine (un processo figlio è il
  modo più semplice di garantirlo);
- la stessa analisi limitata di `xiox analyze` senza amministratore, e il nucleo `xiox-observer` con
  le sue soglie: crescita di 2 GiB, 3 worktree nuovi;
- l'elenco delle sessioni si rilegge al massimo una volta l'ora.

**Fotografia di partenza salvata** su disco, accanto all'eseguibile: la crescita si vede anche
attraverso i riavvii. Dopo un avviso la fotografia si aggiorna: il successivo richiede altra
crescita. La condizione "poco spazio libero" si riarma quando torna sopra la soglia.

**Notifiche** di Windows, una per fatto (più fatti insieme: un riepilogo). Il clic apre Xiox.
**Avvisi recenti**: gli ultimi 50, visibili nella finestra.

La finestra elevata tratta ciò che la sentinella scrive come **dati da mostrare**, non fidati: mai
percorsi da cancellare, comandi da eseguire o impostazioni che allarghino ciò che fa.

### 4. Pulizia automatica (regole da approvare a parte, prima del passo 3)

- Un elenco proprio di voci, **vuoto di fabbrica**, scelto in Settings → Sentinel. Le spunte della
  pagina Cleanup non contano.
- Si possono scegliere solo voci di **file** spedite con Xiox (categorie di sistema e regole incluse;
  le azioni native restano fuori), di livello `Recommended` o `Optional`.
- **Si cancella solo dentro il profilo dell'utente**, controllando ogni percorso al momento della
  cancellazione, qualunque cosa dica la voce: l'indicazione "richiede l'amministratore" non basta
  (alcune voci senza di essa puntano anche in `Windows` o `ProgramData`, e le regole incluse non ce
  l'hanno). Ciò che sta fuori si salta e non conta come errore; una voce senza nulla nel profilo non
  si può scegliere.
- **Mai** le voci `Caution`.
- **Mai** i cookie, qualunque sia il loro livello: la pulizia a tempo non deve far uscire dai siti.
- **Mai** le regole Winapp2: si aggiornano da sole e cambierebbero ciò che si cancella.
- **Mai** il Cestino: Developers ci mette le cancellazioni recuperabili e le cartelle `danger`;
  svuotarlo a tempo le renderebbe definitive.
- File temporanei solo se più vecchi di 24 ore, sempre.
- Stessi blocchi del percorso a mano (programma aperto: voce saltata), prima l'analisi e poi la
  cancellazione di ciò che l'analisi ha trovato, stesso codice.
- Se un aggiornamento di Xiox aggiunge un avvertimento a una voce scelta, la voce esce dall'elenco e
  l'utente è avvisato.
- Quando: ogni giorno, settimana (di fabbrica) o mese; se il PC era spento, alla prima occasione, non
  prima di 10 minuti dall'accesso. Mai mentre la finestra analizza o pulisce.
- Alla fine una notifica (quanto liberato, quante voci saltate) e il dettaglio negli avvisi recenti.

### 5. Passi di consegna (un piano ciascuno)

1. Sentinella: tray, chiusura in tray, avvio con Windows, impostazioni.
2. Osservatore, notifiche, avvisi recenti.
3. Pulizia automatica, dopo l'ok separato alle regole.

## Lasciato a chi costruisce

- `tray-icon` + `muda` oppure `Shell_NotifyIconW` di `windows-sys`, e il meccanismo delle notifiche,
  purché funzionino senza diritti e senza crate nuove.
- Come sentinella e finestra si parlano; formato dei file di stato; disposizione in Settings.

## Verifica

- Test (CI) sulle decisioni pure: soglie e riarmo, voci ammesse alla pulizia automatica (mai
  `Caution`, cookie, Winapp2, Cestino, né un percorso fuori dal profilo), interruttori (principale e
  dipendenti), quando tocca una pulizia, budget della coda dei progetti.
- Sulla macchina vera, da provare prima di dire che funziona: la notifica compare da un eseguibile
  non firmato; `Open Xiox` con la finestra aperta non chiede una seconda conferma; dopo la chiusura
  non resta alcun processo elevato; la memoria della sentinella a riposo (misurata, non promessa).
