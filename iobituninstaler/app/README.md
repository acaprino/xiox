# sgombro: disinstallazione profonda per Windows

`sgombro` toglie un programma da Windows e poi va a cercare tutto quello che di solito resta in giro: cartelle in AppData e ProgramData, chiavi di registro, voci di avvio automatico, servizi, attività pianificate, collegamenti, componenti COM, regole del firewall e dati Prefetch.

Prima di cancellare può fare un backup dei residui, che si ripristina con un comando. C'è anche un **monitor delle installazioni** che gira in sottofondo: annota cosa crea ogni installazione, così quando disinstalli quel programma puoi togliere anche quelle modifiche.

Le parti sono due:

- **`sgombro.exe`**, lo strumento da riga di comando. Non apre finestre.
- **la libreria Rust `sgombro`**, con gli stessi moduli, da usare nei tuoi programmi.

---

## Indice

1. [Compilazione](#1-compilazione)
2. [Avvio rapido](#2-avvio-rapido)
3. [Comandi](#3-comandi)
4. [Come funziona la disinstallazione profonda](#4-come-funziona-la-disinstallazione-profonda)
5. [Regole di sicurezza](#5-regole-di-sicurezza)
6. [Monitor delle installazioni](#6-monitor-delle-installazioni)
7. [Backup, ripristino e punti di ripristino](#7-backup-ripristino-e-punti-di-ripristino)
8. [Diritti di amministratore](#8-diritti-di-amministratore)
9. [Dove salva i dati](#9-dove-salva-i-dati)
10. [Uso come libreria](#10-uso-come-libreria)
11. [Codici di uscita e uso negli script](#11-codici-di-uscita-e-uso-negli-script)
12. [Limiti noti](#12-limiti-noti)

---

## 1. Compilazione

Serve Rust 1.85 o successivo (edizione 2024).

```powershell
cd app
cargo build --release
# eseguibile: app\target\release\sgombro.exe
```

Per lanciarlo da qualunque cartella, copia `sgombro.exe` in una cartella che sta nel `PATH`, per esempio `C:\Tools`.

Test automatici:

```powershell
cargo test
```

I test comprendono un giro completo di backup, cancellazione e ripristino. Lo fanno su una chiave di registro e su una cartella temporanea create apposta, poi le eliminano.

---

## 2. Avvio rapido

```powershell
sgombro elenco                       # programmi installati, numerati
sgombro residui 12                   # cosa resterebbe del n. 12 (sola lettura)
sgombro disinstalla 12               # disinstalla + scansione + pulizia guidata
sgombro monitor avvia                # da ora registra ogni installazione
sgombro monitor autoavvio-si         # e riparte con Windows
```

Il programma si può indicare col **numero** di `sgombro elenco` oppure con **una parte del nome**, per esempio `sgombro disinstalla "7-Zip"`. Se il nome corrisponde a più programmi, `sgombro` li elenca e chiede il numero.

---

## 3. Comandi

Tutti i comandi hanno anche un nome inglese tra parentesi, comodo negli script.

### Programmi

| Comando | Cosa fa |
|---|---|
| `elenco` (`list`) | Elenca i programmi installati con numero, dimensione, data e editore. |
| `info <prog>` | Mostra i dettagli: cartella, voce di registro, disinstallatore, nomi usati per cercare i residui, eventuale cartella condivisa. |
| `disinstalla <prog>` (`uninstall`) | Avvia il disinstallatore del programma, aspetta che finisca, esegue la scansione profonda e chiede cosa eliminare. |
| `forza <prog>` (`force`) | Come `disinstalla` ma **salta il disinstallatore**. Serve per programmi con il disinstallatore rotto o mancante: viene rimossa anche la voce di disinstallazione. |
| `residui <prog>` (`scan`) | **Solo lettura**: mostra cosa verrebbe trovato. Non cancella niente. |

Opzioni di `elenco`:

| Opzione | Effetto |
|---|---|
| `--cerca=testo` | Filtra per nome o editore. |
| `--recenti` (`--giorni=N`) | Installati negli ultimi 10 giorni, o negli ultimi N. |
| `--grandi` (`--mb=N`) | Più grandi di 500 MB, o di N MB. |
| `--sistema` | Include i componenti di sistema (runtime, aggiornamenti), di solito nascosti. |
| `--json` | Uscita in JSON. |

Opzioni di `disinstalla` e `forza`:

| Opzione | Effetto |
|---|---|
| `--silenzioso` | Usa la disinstallazione silenziosa se il programma la prevede (`QuietUninstallString`, oppure `/qb` per i pacchetti MSI). |
| `--punto-ripristino` | Crea prima un punto di ripristino di Windows. Servono i diritti di amministratore e il Ripristino configurazione di sistema attivo. |
| `--nessun-backup` | Non salva la copia dei residui prima di eliminarli. Il backup è attivo per impostazione predefinita. |
| `--definitivo` | Cancella i file invece di spostarli nel Cestino. Il Cestino è il comportamento predefinito. |
| `--si` | Non fa domande ed elimina solo gli elementi già spuntati. |

### La revisione dei residui

Dopo la scansione `sgombro` mostra i residui raggruppati per tipo:

```
 File e cartelle (2)
  [x]   1  C:\Users\tu\AppData\Roaming\Esempio   Cartella dati con il nome del programma · 12 MB
  [ ]   2  C:\ProgramData\Esempio                Cartella con il nome del programma (molti file: controlla)
 Registro (3)
  [x]   3  HKCU\Software\Esempio                 Chiave con il nome del programma
  ...
Invio = elimina i selezionati · numeri (es. 2,5-7) = cambia selezione · t = tutti · n = nessuno · q = esci senza eliminare
```

- `[x]` vuol dire spuntato, verrà eliminato. `[ ]` vuol dire che resta.
- Scrivi dei numeri, anche intervalli come `2,5-7`, per invertire la spunta.
- Premi **Invio** per eliminare quello che è spuntato. Con `q` esci senza toccare niente.

### Monitor delle installazioni

| Comando | Cosa fa |
|---|---|
| `monitor stato` | Dice se il monitor è attivo, cosa sta facendo e quante installazioni ha registrato. |
| `monitor avvia` / `monitor ferma` | Avvia o ferma il processo in sottofondo. |
| `monitor autoavvio-si` / `autoavvio-no` | Avvio automatico all'accesso a Windows. Scrive in `HKCU\…\Run` un comando `conhost.exe --headless`, così all'accesso non si apre nessuna finestra. |
| `monitor esegui` | Fa girare il monitor in primo piano. Ctrl+C per uscire. |
| `monitor prova` | Misura quanto dura un'istantanea del sistema. Sola lettura. |
| `registra <setup.exe/.msi>` | Fotografa il sistema, avvia l'installazione, aspetta che finisca e registra le differenze. |
| `registri` | Elenco delle installazioni registrate, con un numero per ciascuna. |
| `registro <n>` | Tutte le modifiche registrate per quell'installazione. |
| `pulisci-registro <n>` | Rimuove quello che l'installazione ha creato ed è ancora presente. Sono spuntati in partenza solo gli elementi legati alla cartella o al nome del programma. Accetta le stesse opzioni di `disinstalla`. |

### Backup e cronologia

| Comando | Cosa fa |
|---|---|
| `backup` | Elenco dei backup, con data, numero di elementi e dimensione. |
| `ripristina <n>` | Rimette tutto al suo posto: file, chiavi, valori, attività, servizi. |
| `elimina-backup <n>` | Cancella un backup. |
| `cronologia` | Disinstallazioni fatte, cosa è stato rimosso e lo spazio recuperato. |
| `admin` | Apre un nuovo terminale come amministratore (Windows chiede conferma), già posizionato nella cartella di `sgombro`. |

---

## 4. Come funziona la disinstallazione profonda

Le fasi sono quattro.

**1. Impronta, prima di disinstallare.** Finché i file del programma ci sono ancora, `sgombro` raccoglie:

- **la cartella del programma**, presa nell'ordine da `InstallLocation`, dalla cartella di `DisplayIcon` e dalla cartella di `UninstallString`. È lo stesso ordine dell'originale;
- **i nomi da cercare**: il nome visualizzato, lo stesso nome senza versione e architettura (`7-Zip 26.02 (x64)` diventa `7-Zip`), il nome della voce di registro (senza `_is1` e senza i GUID) e il nome della cartella di installazione;
- **la cartella dell'editore**. Dal nome vengono tolti `Inc.`, `Co.,Ltd.` e `Software GmbH`. Il nome viene scartato se è `Microsoft` o `Windows` oppure se ha 3 caratteri o meno;
- **gli eseguibili del programma**, che servono per riconoscere Prefetch e tracce di rete.

**2. Disinstallatore.** `sgombro` lo avvia (per i pacchetti MSI `/I` viene trasformato in `/X`) e aspetta che finisca. Aspetta anche i processi che il disinstallatore lancia, come le copie temporanee `Au_.exe` o `unins*.exe` comparse dopo l'avvio, fino a un'ora al massimo. Se il programma risulta ancora installato, i residui non vengono toccati.

**3. Scansione profonda.** Ecco dove cerca:

| Dove | Come riconosce il residuo |
|---|---|
| `HKCU\Software`, `HKLM\SOFTWARE`, `HKLM\SOFTWARE\WOW6432Node` | Chiave con il nome esatto del programma, oppure `Editore\Programma`. La chiave dell'editore va via solo se resta vuota. |
| Run / RunOnce (utente e computer, 64 e 32 bit) | Il comando punta alla cartella del programma. |
| App Paths | Il percorso punta alla cartella del programma. |
| SharedDLLs, Installer\Folders | Il percorso registrato sta dentro la cartella. |
| Servizi (`CurrentControlSet\Services`) | `ImagePath` avvia un file del programma. |
| Componenti COM (`Classes\CLSID`, 64/32 bit e utente) | `InprocServer32` o `LocalServer32` puntano alla cartella. |
| Tracing (`<exe>_RASAPI32`, `<exe>_RASMANCS`) | Prende il nome da un eseguibile del programma. |
| MuiCache, Compatibility Assistant | La voce si riferisce a un file del programma. |
| Regole del firewall | `App=` punta alla cartella. |
| AppData Roaming, Local, Local\Programs, LocalLow, ProgramData, Temp, profilo predefinito | Cartella con il nome esatto del programma, oppure `Editore\Programma`. |
| Cartella utente `.nome` | Per esempio `C:\Users\tu\.programma`. |
| Menu Start (utente e comune), Avvio veloce, Desktop (utente e pubblico) | Collegamenti `.lnk`/`.url` che puntano alla cartella, e cartelle del menu Start con il nome del programma. |
| `Windows\Prefetch` | File `NOMEEXE-*.pf` degli eseguibili del programma. |
| Attività pianificate (`System32\Tasks`) | Il `<Command>` dell'attività avvia un file del programma. |
| Registro del monitor | Quello che l'installazione aveva creato ed è ancora presente. È spuntato solo se è legato alla cartella o al nome del programma. |

**4. Pulizia.** L'ordine è: servizi (fermati e poi eliminati), attività pianificate, valori di registro, chiavi, file e cartelle. Se un file è in uso, la cancellazione viene programmata **al prossimo riavvio**.

I nomi vengono confrontati in modo **esatto**, non per somiglianza: una cartella che si chiama soltanto in modo simile al programma non viene presa. È la stessa scelta dell'originale.

---

## 5. Regole di sicurezza

Queste regole valgono sempre e non si possono disattivare:

- **Cartella condivisa.** Se un altro programma installato ha i suoi file nella stessa cartella, la scansione profonda **si ferma**. Restano solo la voce di disinstallazione e le modifiche registrate dal monitor.
- **Cartelle mai eliminate:** le radici dei dischi, `Windows` e tutto quello che contiene (con le uniche eccezioni dei file Prefetch e delle attività), `Program Files` e `Program Files (x86)`, `ProgramData`, il profilo utente, `AppData` e le sue sottocartelle principali, Desktop, Documenti, Download, menu Start, `Package Cache`, `Windows\Installer`.
- **Nomi mai usati per cercare:** `Microsoft`, `Windows`, `Classes`, `Clients`, `Intel`, `Wow6432Node`, `Common Files`, `Programs`, `Temp`, `Packages` e altri nomi generici (l'elenco completo è in `src/scan.rs`). Sono esclusi anche i nomi di 3 caratteri o meno e le classi di file di sistema (`exefile`, `dllfile`, `lnkfile` e simili).
- **Dischi rimovibili:** non vengono mai analizzati.
- **Confronto sui percorsi:** avviene sempre sul separatore, quindi `C:\App` non comprende `C:\App2`. Un valore vuoto non corrisponde mai a nulla.
- **Cartelle con il nome giusto ma più di 100 elementi:** vengono mostrate ma lasciate **non spuntate**, così le controlli tu.
- **Conferma:** senza `--si` non viene cancellato nulla prima che tu abbia visto l'elenco.

---

## 6. Monitor delle installazioni

Il programma originale usa driver di sistema per osservare file e registro mentre l'installazione è in corso. `sgombro` invece **confronta due istantanee**, una presa prima e una dopo, e non installa driver.

**Monitor automatico** (`sgombro monitor avvia`). È lo stesso `sgombro.exe` che gira in sottofondo, in una sola copia.

1. All'avvio fotografa il sistema. Ci vogliono da 30 a 60 secondi in base a quanti programmi hai. L'istantanea viene aggiornata ogni 30 minuti, così è sempre pronta *prima* che parta un'installazione.
2. Ogni 2 secondi controlla i processi. Riconosce come installazione un processo nuovo con `setup`, `install` o `instal` nel nome, oppure un `msiexec` lanciato da te. Ignora browser, Explorer, servizi di Windows, Windows Update e simili.
3. Segue l'installazione e tutti i processi figli fino alla fine, con un'ora al massimo come nell'originale e 15 secondi di attesa finale.
4. Prende la seconda istantanea e salva il **registro dell'installazione**.
5. Anche senza un processo riconoscibile, se compare un nuovo programma tra quelli installati salva comunque un registro.

**Monitor manuale** (`sgombro registra setup.exe`) fa lo stesso per una singola installazione scelta da te.

**Cosa viene registrato** (solo gli elementi *creati*):

- file e cartelle nuovi in Program Files (64 e 32 bit), ProgramData, AppData (Roaming, Local, LocalLow), Desktop (utente e pubblico), `System32\Tasks` e `System32\drivers`. Per ogni ramo nuovo viene registrata solo la cartella più alta;
- chiavi di registro nuove in `HKLM\SOFTWARE`, `HKCU\Software` e nei servizi;
- valori nuovi in Run/RunOnce, SharedDLLs, Installer\Folders e nelle regole del firewall;
- servizi, attività pianificate, avvii automatici e registrazioni COM, conteggiati a parte.

**Cosa viene ignorato perché è rumore:** cartelle temporanee e cache, profili dei browser, Windows Defender, OneDrive, `node_modules`, `.git` e simili. Nel registro sono ignorati Explorer, `Local Settings`, AppCompat, gli aggiornamenti di Windows e la crittografia.

Quando disinstalli un programma registrato, le sue modifiche compaiono tra i residui con la nota *«registrato all'installazione»*. Se l'hai già disinstallato in un altro modo, usa `sgombro pulisci-registro <n>`.

> **Nota.** L'istantanea vede tutto quello che cambia nel sistema mentre l'installazione è in corso, anche le modifiche fatte da altri programmi in quegli stessi minuti. Per questo, in fase di disinstallazione, sono spuntati in partenza solo gli elementi legati alla cartella o al nome del programma. Gli altri li controlli tu.

---

## 7. Backup, ripristino e punti di ripristino

Se un elemento non si riesce a copiare (per esempio un file in uso), **non viene eliminato**: resta al suo posto e viene segnalato.

Con il backup attivo, prima di eliminare `sgombro` salva in `%LOCALAPPDATA%\Sgombro\backups\<data>_<programma>\`:

| Elemento | Come viene salvato | Come viene ripristinato |
|---|---|---|
| Chiave di registro, servizio | `reg export` in un file `.reg` | `reg import` (un servizio torna attivo dopo il riavvio) |
| Valore di registro | Tipo e dati, nel `manifest.json` | Riscritto identico |
| File e cartelle | Copia completa in `files\` | Ricopiati al loro posto |
| Attività pianificata | Il file XML dell'attività | `schtasks /Create /XML` |

`sgombro ripristina <n>` rimette tutto a posto. Il backup resta disponibile finché non lo elimini con `elimina-backup`.

Con `--punto-ripristino` viene creato anche un **punto di ripristino di Windows** di tipo «disinstallazione applicazione». Si gestisce dal Ripristino configurazione di sistema (`rstrui.exe`). Windows ne crea al massimo uno ogni 24 ore, se non è stato configurato diversamente.

Il **Cestino** è attivo per impostazione predefinita: i file eliminati si possono recuperare anche da lì. Con `--definitivo` vengono cancellati del tutto, ma restano nel backup se il backup è attivo.

---

## 8. Diritti di amministratore

Senza diritti di amministratore `sgombro` funziona lo stesso, ma non riesce a rimuovere chiavi in `HKLM`, servizi, attività pianificate di sistema e file in Program Files. Quegli elementi finiscono nell'elenco «Non rimosso», con il motivo accanto.

Per avere i diritti completi:

```powershell
sgombro admin        # oppure apri il terminale con "Esegui come amministratore"
```

Il disinstallatore di ogni programma chiede comunque i suoi permessi tramite la finestra del Controllo account utente di Windows.

---

## 9. Dove salva i dati

Tutto sta in `%LOCALAPPDATA%\Sgombro\`:

```
Sgombro\
  logs\<data>.json          registri delle installazioni (monitor)
  backups\<id>\             manifest.json + file, .reg, .xml salvati
  history.json              cronologia delle disinstallazioni
  daemon.json               stato del monitor in sottofondo
```

Per togliere `sgombro` dal computer: `sgombro monitor ferma`, poi `sgombro monitor autoavvio-no`, poi cancella questa cartella e l'eseguibile.

---

## 10. Uso come libreria

In `Cargo.toml`:

```toml
[dependencies]
sgombro = { path = "percorso/di/app" }
```

Esempio completo:

```rust
use sgombro::{programs, scan, clean, monitor};

fn main() {
    // 1. programmi installati
    let all = programs::list_programs(false);
    let p = all.iter().find(|p| p.name.starts_with("Esempio")).expect("non trovato");

    // 2. impronta PRIMA di disinstallare (servono ancora i suoi file)
    let fp = scan::fingerprint(p, &all);

    // 3. disinstallatore (o salta questo passo per una rimozione forzata)
    let cmd = programs::uninstall_command(p, /*silenzioso*/ true);
    let (file, args) = sgombro::util::split_command(&cmd);
    if let Some(h) = sgombro::util::shell_start(&file, &args, "open", true) {
        sgombro::util::wait_process(h, u32::MAX);
        sgombro::util::close_handle(h);
    }

    // 4. scansione profonda
    let (residui, note) = scan::scan_leftovers(&fp, false, |fase| println!("{fase}"));
    for n in note { eprintln!("{n}"); }

    // 5. backup facoltativo + pulizia
    let scelti: Vec<_> = residui.into_iter().filter(|r| r.checked).collect();
    let backup = clean::make_backup(&p.name, &scelti, |_| {});
    let esito = clean::clean(&scelti, /*Cestino*/ true, |_| {});
    println!("rimossi {}, al riavvio {}, falliti {}", esito.removed.len(), esito.on_reboot.len(), esito.failed.len());

    // 6. eventuale ripristino
    let _ = clean::restore(&backup);

    // monitor: istantanee e confronto
    let prima = monitor::take_snapshot(&|| false);
    // ... installazione ...
    let dopo = monitor::take_snapshot(&|| false);
    let modifiche = monitor::diff(&prima, &dopo);
    println!("{} elementi creati", modifiche.len());
}
```

Moduli e funzioni principali:

| Modulo | Elementi principali |
|---|---|
| `programs` | `Program` (nome, editore, versione, cartella, voce di registro…), `list_programs`, `still_installed`, `uninstall_command`, `programs_sharing` |
| `scan` | `Leftover` (tipo, percorso, valore, nota, dimensione, `checked`), `Kind`, `Fingerprint`, `fingerprint`, `scan_leftovers`, `publisher_folder`, `name_without_version`, `collapse` |
| `clean` | `make_backup`, `clean`, `remove`, `restore`, `list_backups`, `delete_backup`, `create_restore_point`, `load_history`/`add_history` |
| `monitor` | `Snapshot`, `take_snapshot`, `diff`, `InstallLog`, `build_log`, `save_log`/`load_logs`/`logs_for`, `run_daemon`, `start_daemon`/`stop_daemon`, `set_autostart` |
| `util` | `is_inside`, `mentions_dir`, `is_protected_dir`, `on_removable_drive`, `shell_start`, `processes`, `descendants`, `is_admin`, `data_dir` |

`Leftover` e `InstallLog` si possono serializzare (serde), quindi si salvano e si rileggono in JSON.

---

## 11. Codici di uscita e uso negli script

| Codice | Significato |
|---|---|
| 0 | Riuscito, oppure nessuna azione necessaria |
| 1 | Programma, registro o backup non trovato; operazione annullata; programma ancora installato |
| 2 | Comando sconosciuto |
| 3 | Pulizia fatta, ma alcuni elementi non sono stati rimossi |

Esempi:

```powershell
sgombro elenco --json > programmi.json
sgombro residui "Esempio" --json > residui.json
sgombro disinstalla "Esempio" --silenzioso --si
$env:NO_COLOR = 1   # uscita senza colori
```

---

## 12. Limiti noti

- **Monitor senza driver.** Le istantanee vedono solo gli elementi *creati*. Le modifiche e le cancellazioni fatte da un'installazione non vengono registrate, al contrario dell'originale, che con i suoi driver le vede. Le cartelle di sistema di Windows, a parte Tasks e drivers, restano fuori dall'istantanea.
- **Monitor e risorse.** L'istantanea completa tiene in memoria l'elenco di file e chiavi, nell'ordine di qualche centinaio di MB su computer con molti programmi. Ogni aggiornamento dura circa un minuto.
- **Database dell'originale.** Non ci sono il database dei «programmi ostinati» né l'elenco delle eccezioni scaricato da Internet. La scansione segue solo le regole descritte qui sopra.
- **App dello Store, estensioni dei browser, aggiornamenti di Windows:** per ora non sono gestiti.
- **TypeLib ed estensioni della shell:** l'originale le controlla, qui non sono ancora coperte.
- **Livelli di scansione.** Nell'originale il livello di scansione cambia solo l'esclusione dei dischi rimovibili. Qui i dischi rimovibili sono sempre esclusi e non c'è un livello da scegliere.

Le regole prese dal programma originale, con gli indirizzi delle funzioni da cui vengono, sono in `MECHANICS.md`.
