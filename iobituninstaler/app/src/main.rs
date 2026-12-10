//! `sgombro` — command line for the deep uninstaller library.

mod render;

use render::{BLUE, DIM, FG, GREEN, Line, RED, YELLOW};
use sgombro::clean::{self, CleanResult, HistoryEntry};
use sgombro::monitor;
use sgombro::programs::{self, Program};
use sgombro::scan::{self, Kind, Leftover};
use sgombro::util::*;
use std::io::{BufRead, Write};
use std::time::Instant;

// ------------------------------------------------------------------ output

fn enable_colors() {
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE, SetConsoleMode,
    };
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(h, &mut mode) != 0 {
            SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        }
    }
}

fn color_on() -> bool {
    std::env::var("NO_COLOR").is_err()
}

fn print_lines(lines: &[Line]) {
    let mut out = std::io::stdout().lock();
    for l in lines {
        for (s, c) in &l.0 {
            if color_on() && *c != FG {
                let _ = write!(out, "\x1b[38;2;{};{};{}m{s}\x1b[0m", c[0], c[1], c[2]);
            } else {
                let _ = write!(out, "{s}");
            }
        }
        let _ = writeln!(out);
    }
}

fn say(s: impl Into<String>, c: render::Rgb) {
    print_lines(&[Line::plain(s, c)]);
}

fn ask(q: &str) -> String {
    print!("{q}");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

fn pad(s: &str, n: usize) -> String {
    let c = s.chars().count();
    if c > n {
        let t: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    } else {
        format!("{s}{}", " ".repeat(n - c))
    }
}

// ------------------------------------------------------------------ args

struct Args {
    cmd: String,
    pos: Vec<String>,
    flags: Vec<String>,
}

impl Args {
    fn has(&self, names: &[&str]) -> bool {
        self.flags.iter().any(|f| names.contains(&f.as_str()))
    }
    fn value(&self, name: &str) -> Option<String> {
        self.flags.iter().find_map(|f| f.strip_prefix(&format!("{name}=")).map(String::from))
    }
}

fn parse(raw: &[String]) -> Args {
    let mut pos = vec![];
    let mut flags = vec![];
    for a in raw {
        if a.starts_with("--") {
            flags.push(a.trim_start_matches("--").to_string());
        } else if a.starts_with('-') && a.len() == 2 {
            flags.push(a[1..].to_string());
        } else {
            pos.push(a.clone());
        }
    }
    let cmd = if pos.is_empty() { String::new() } else { pos.remove(0).to_lowercase() };
    Args { cmd, pos, flags }
}

fn main() {
    enable_colors();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.iter().any(|a| a == "--daemon") {
        monitor::run_daemon();
        return;
    }
    if let Some(i) = raw.iter().position(|a| a == "--screenshot") {
        let path = raw.get(i + 1).cloned().unwrap_or_else(|| "screenshot.png".into());
        screenshot(std::path::Path::new(&path));
        return;
    }
    let a = parse(&raw);
    let code = match a.cmd.as_str() {
        "" | "aiuto" | "help" | "h" => {
            print_lines(&help_lines());
            0
        }
        "elenco" | "list" | "ls" => cmd_list(&a),
        "info" => cmd_info(&a),
        "disinstalla" | "uninstall" | "rm" => cmd_uninstall(&a, false),
        "forza" | "force" => cmd_uninstall(&a, true),
        "residui" | "leftovers" | "scan" => cmd_scan(&a),
        "monitor" => cmd_monitor(&a),
        "registra" | "record" => cmd_record(&a),
        "registri" | "logs" => cmd_logs(),
        "registro" | "log" => cmd_log(&a),
        "pulisci-registro" | "clean-log" => cmd_clean_log(&a),
        "backup" | "backups" => cmd_backups(),
        "ripristina" | "restore" => cmd_restore(&a),
        "elimina-backup" | "delete-backup" => cmd_delete_backup(&a),
        "cronologia" | "history" => cmd_history(),
        "admin" => {
            if is_admin() {
                say("Hai già i diritti di amministratore.", GREEN);
            } else {
                let exe = std::env::current_exe().unwrap_or_default();
                let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
                let params = format!("/k cd /d \"{dir}\" && sgombro aiuto");
                match shell_start("cmd.exe", &params, "runas", false) {
                    Some(h) => {
                        close_handle(h);
                        say("Aperto un nuovo terminale come amministratore: continua da lì.", GREEN);
                    }
                    None => say("Richiesta annullata.", YELLOW),
                }
            }
            0
        }
        other => {
            say(format!("Comando sconosciuto: {other}. Scrivi «sgombro aiuto»."), RED);
            2
        }
    };
    std::process::exit(code);
}

fn help_lines() -> Vec<Line> {
    let c = |cmd: &str, d: &str| Line::plain("  ", FG).push(pad(cmd, 48), GREEN).push(d.to_string(), FG);
    let mut v = vec![
        Line::plain("sgombro", GREEN).push(" — disinstallazione profonda per Windows, a riga di comando", FG),
        Line::plain("Rimuove il programma e ogni residuo: file, registro, servizi, attività, collegamenti.", DIM),
        Line::default(),
        Line::plain("PROGRAMMI", BLUE),
        c("elenco [--cerca=testo] [--recenti] [--grandi]", "programmi installati (numerati)"),
        c("info <numero|nome>", "dettagli e cartella di un programma"),
        c("disinstalla <numero|nome> [opzioni]", "disinstalla + scansione profonda + pulizia"),
        c("forza <numero|nome>", "salta il disinstallatore rotto e rimuove tutto"),
        c("residui <numero|nome>", "solo scansione: mostra cosa resterebbe (non cancella)"),
        Line::default(),
        Line::plain("MONITOR INSTALLAZIONI", BLUE),
        c("monitor avvia | ferma | stato", "processo in sottofondo che registra le installazioni"),
        c("monitor autoavvio-si | autoavvio-no", "avvio automatico con Windows"),
        c("registra <setup.exe|.msi>", "installa registrando ogni modifica al sistema"),
        c("registri / registro <n>", "installazioni registrate e loro dettagli"),
        c("pulisci-registro <n>", "rimuove ciò che quell'installazione ha creato"),
        Line::default(),
        Line::plain("BACKUP E CRONOLOGIA", BLUE),
        c("backup / ripristina <n> / elimina-backup <n>", "copie dei residui eliminati"),
        c("cronologia", "disinstallazioni fatte e spazio recuperato"),
        Line::default(),
        Line::plain("OPZIONI DI disinstalla", BLUE),
        c("--silenzioso", "usa la disinstallazione silenziosa se esiste"),
        c("--punto-ripristino", "crea un punto di ripristino di Windows prima"),
        c("--nessun-backup  --definitivo", "niente copia di sicurezza / niente Cestino"),
        c("--si", "conferma da solo (elimina solo gli elementi già spuntati)"),
        c("--json", "uscita in JSON (elenco, residui)"),
    ];
    if !is_admin() {
        v.push(Line::default());
        v.push(Line::plain("Senza diritti di amministratore alcune voci di sistema non si possono rimuovere: «sgombro admin».", YELLOW));
    }
    v
}

// ------------------------------------------------------------------ programs

fn settings_lists(a: &Args) -> Vec<Program> {
    programs::list_programs(a.has(&["sistema", "system"]))
}

fn filtered(a: &Args) -> Vec<(usize, Program)> {
    let all = settings_lists(a);
    let q = a.value("cerca").or_else(|| a.value("search")).unwrap_or_default().to_lowercase();
    let recent: i64 = a.value("giorni").and_then(|v| v.parse().ok()).unwrap_or(10);
    let large: u64 = a.value("mb").and_then(|v| v.parse().ok()).unwrap_or(500);
    all.into_iter()
        .enumerate()
        .map(|(i, p)| (i + 1, p))
        .filter(|(_, p)| q.is_empty() || p.name.to_lowercase().contains(&q) || p.publisher.to_lowercase().contains(&q))
        .filter(|(_, p)| !a.has(&["recenti", "recent"]) || p.install_days_ago().map(|d| d <= recent).unwrap_or(false))
        .filter(|(_, p)| !a.has(&["grandi", "large"]) || p.size_kb / 1024 >= large)
        .collect()
}

fn list_lines(rows: &[(usize, Program)]) -> Vec<Line> {
    let mut v = vec![Line::plain(
        format!("  {}  {}  {}  {}  {}", pad("N.", 4), pad("Nome", 44), pad("Dimensione", 11), pad("Installato", 11), "Editore"),
        DIM,
    )];
    for (i, p) in rows {
        let size = if p.size_kb > 0 { human_size(p.size_kb * 1024) } else { "—".into() };
        let date = p.date_display();
        v.push(
            Line::plain(format!("  {}  ", pad(&i.to_string(), 4)), DIM)
                .push(pad(&p.name, 44), FG)
                .push(format!("  {}  ", pad(&size, 11)), BLUE)
                .push(format!("{}  ", pad(if date.is_empty() { "—" } else { &date }, 11)), DIM)
                .push(pad(&p.publisher, 30), DIM),
        );
    }
    v
}

fn cmd_list(a: &Args) -> i32 {
    let rows = filtered(a);
    if a.has(&["json"]) {
        let v: Vec<&Program> = rows.iter().map(|(_, p)| p).collect();
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
        return 0;
    }
    print_lines(&list_lines(&rows));
    let total: u64 = rows.iter().map(|(_, p)| p.size_kb).sum();
    say(format!("\n{} programmi · {} in totale. Disinstalla con: sgombro disinstalla <N.>", rows.len(), human_size(total * 1024)), DIM);
    0
}

/// A number from `elenco` or part of the name; exactly one program must match.
fn pick(a: &Args) -> Option<(Program, Vec<Program>)> {
    let all = settings_lists(a);
    let Some(q) = a.pos.first() else {
        say("Indica il programma: numero di «sgombro elenco» o parte del nome.", RED);
        return None;
    };
    if let Ok(n) = q.parse::<usize>() {
        if n >= 1 && n <= all.len() {
            return Some((all[n - 1].clone(), all));
        }
    }
    let ql = a.pos.join(" ").to_lowercase();
    let exact: Vec<&Program> = all.iter().filter(|p| p.name.to_lowercase() == ql).collect();
    let hits: Vec<&Program> = if exact.len() == 1 { exact } else { all.iter().filter(|p| p.name.to_lowercase().contains(&ql)).collect() };
    match hits.len() {
        0 => {
            say(format!("Nessun programma corrisponde a «{ql}»."), RED);
            None
        }
        1 => Some((hits[0].clone(), all.clone())),
        _ => {
            say(format!("Più programmi corrispondono a «{ql}»: indica il numero.", ), YELLOW);
            let rows: Vec<(usize, Program)> = all.iter().enumerate().filter(|(_, p)| p.name.to_lowercase().contains(&ql)).map(|(i, p)| (i + 1, p.clone())).collect();
            print_lines(&list_lines(&rows));
            None
        }
    }
}

fn cmd_info(a: &Args) -> i32 {
    let Some((p, all)) = pick(a) else { return 1 };
    let fp = scan::fingerprint(&p, &all);
    let rows = [
        ("Nome", p.name.clone()),
        ("Versione", p.version.clone()),
        ("Editore", p.publisher.clone()),
        ("Installato il", p.date_display()),
        ("Dimensione", if p.size_kb > 0 { human_size(p.size_kb * 1024) } else { "—".into() }),
        ("Cartella", fp.folder.clone().unwrap_or_else(|| "—".into())),
        ("Voce di registro", format!("{}\\{}", p.hive, p.key_path)),
        ("Disinstallatore", p.uninstall_string.clone()),
        ("Silenzioso", if p.quiet_uninstall_string.is_empty() { "non disponibile".into() } else { p.quiet_uninstall_string.clone() }),
        ("Nomi cercati", fp.names.join(", ")),
        ("Cartella editore", fp.publisher.clone().unwrap_or_else(|| "—".into())),
        ("Eseguibili", format!("{}", fp.exes.len())),
    ];
    for (k, v) in rows {
        print_lines(&[Line::plain(format!("  {}", pad(k, 18)), DIM).push(v, FG)]);
    }
    if !fp.shared_with.is_empty() {
        say(format!("  Cartella condivisa con: {} (la scansione profonda verrà interrotta per sicurezza)", fp.shared_with.join(", ")), YELLOW);
    }
    let logs = monitor::logs_for(&p.name, &p.id());
    if !logs.is_empty() {
        say(format!("  Installazione registrata dal monitor: {} modifiche note", logs.iter().map(|l| l.items.len()).sum::<usize>()), GREEN);
    }
    0
}

// ------------------------------------------------------------------ uninstall

struct Opts {
    quiet: bool,
    restore_point: bool,
    backup: bool,
    recycle: bool,
    yes: bool,
}

fn opts(a: &Args) -> Opts {
    Opts {
        quiet: a.has(&["silenzioso", "quiet"]),
        restore_point: a.has(&["punto-ripristino", "restore-point"]),
        backup: !a.has(&["nessun-backup", "no-backup"]),
        recycle: !a.has(&["definitivo", "permanent"]),
        yes: a.has(&["si", "sì", "yes", "y"]),
    }
}

fn run_uninstaller(p: &Program, quiet: bool) -> bool {
    let cmd = programs::uninstall_command(p, quiet);
    let (file, args) = split_command(&cmd);
    say(format!("→ Avvio il disinstallatore: {cmd}"), DIM);
    say("  Segui le finestre del programma; qui si aspetta che finisca.", DIM);
    let before: std::collections::HashSet<u32> = processes().iter().map(|p| p.0).collect();
    let Some(h) = shell_start(&file, &args, "open", false) else {
        say("  Impossibile avviare il disinstallatore (annullato o mancante).", YELLOW);
        return false;
    };
    let pid = process_id(h);
    let start = Instant::now();
    while !wait_process(h, 500) && start.elapsed() < monitor::MONITOR_LIMIT {}
    close_handle(h);
    // uninstallers often hand over to a copy in %TEMP%: wait for their children too
    let mut quiet_for = 0;
    while start.elapsed() < monitor::MONITOR_LIMIT && quiet_for < 3 {
        let busy = !descendants(pid).is_empty()
            || processes().iter().any(|(pid, _, n)| {
                // only uninstaller copies that appeared after we started it
                let l = n.to_lowercase();
                !before.contains(pid) && (l == "au_.exe" || l == "un_a.exe" || l.starts_with("unins") || l == "un.exe")
            });
        if busy { quiet_for = 0 } else { quiet_for += 1 }
        std::thread::sleep(std::time::Duration::from_millis(700));
    }
    say(format!("  Disinstallatore terminato dopo {} s.", start.elapsed().as_secs()), DIM);
    true
}

fn cmd_uninstall(a: &Args, force: bool) -> i32 {
    let Some((p, all)) = pick(a) else { return 1 };
    let o = opts(a);
    say(format!("Disinstallazione di {} {}", p.name, p.version), GREEN);
    if !is_admin() {
        say("Attenzione: senza diritti di amministratore alcune voci di sistema resteranno. («sgombro admin»)", YELLOW);
    }
    if !o.yes && ask("Procedere? [s/N] ").to_lowercase() != "s" {
        say("Annullato.", DIM);
        return 1;
    }
    // collect what identifies the program while its files still exist
    let fp = scan::fingerprint(&p, &all);
    if o.restore_point {
        say("→ Creo un punto di ripristino di Windows…", DIM);
        let (ok, out) = clean::create_restore_point(&format!("Prima di disinstallare {}", p.name));
        if ok { say("  Punto di ripristino creato.", GREEN) } else { say(format!("  Non creato: {}", out.lines().next().unwrap_or("Ripristino configurazione di sistema disattivato?")), YELLOW) }
    }
    if force {
        say("→ Rimozione forzata: il disinstallatore del programma viene saltato.", YELLOW);
    } else if !run_uninstaller(&p, o.quiet) {
        say("  Passo alla rimozione forzata dei residui.", YELLOW);
    }
    let still = programs::still_installed(&p);
    if still && !force {
        say(format!("{} risulta ancora installato: disinstallazione annullata? Nessun residuo verrà toccato.", p.name), YELLOW);
        say("Se il disinstallatore è rotto usa: sgombro forza <programma>", DIM);
        return 1;
    }
    let mut left = deep_scan(&fp, true);
    add_logged_items(&p, &fp, &mut left);
    review_and_clean(&p.name, Some(&p), left, &o)
}

fn deep_scan(fp: &scan::Fingerprint, force: bool) -> Vec<Leftover> {
    say("→ Scansione profonda dei residui…", DIM);
    let (left, notes) = scan::scan_leftovers(fp, force, |s| {
        print!("\r  {}", pad(s, 70));
        let _ = std::io::stdout().flush();
    });
    println!("\r  {}", pad("Scansione completata.", 70));
    for n in notes {
        say(format!("  {n}"), YELLOW);
    }
    left
}

/// Items the install monitor recorded for this program and still present.
fn add_logged_items(p: &Program, fp: &scan::Fingerprint, left: &mut Vec<Leftover>) {
    for log in monitor::logs_for(&p.name, &p.id()) {
        for mut it in log.items.into_iter().filter(|i| i.exists()) {
            it.checked = scan::related_to(fp, &it.path) || (!it.value.is_empty() && scan::related_to(fp, &it.value));
            it.logged = true;
            if !left.iter().any(|l| l.kind == it.kind && l.path.eq_ignore_ascii_case(&it.path) && l.value == it.value) {
                left.push(it);
            }
        }
    }
    scan::collapse(left);
}

fn group_order(left: &mut [Leftover]) {
    let rank = |l: &Leftover| match l.kind.group() {
        "File e cartelle" => 0,
        "Registro" => 1,
        "Attività pianificate" => 2,
        _ => 3,
    };
    left.sort_by_key(rank);
}

fn leftover_lines(left: &[Leftover]) -> Vec<Line> {
    let mut v = vec![];
    for g in ["File e cartelle", "Registro", "Attività pianificate", "Servizi di sistema"] {
        let items: Vec<(usize, &Leftover)> = left.iter().enumerate().filter(|(_, l)| l.kind.group() == g).collect();
        if items.is_empty() {
            continue;
        }
        v.push(Line::plain(format!(" {g} ({})", items.len()), BLUE));
        for (i, l) in items {
            let mark = if l.checked { "[x]" } else { "[ ]" };
            let size = if l.size > 0 { format!(" · {}", human_size(l.size)) } else { String::new() };
            let tag = if l.logged { " · registrato all'installazione" } else { "" };
            v.push(
                Line::plain(format!("  {mark} "), if l.checked { GREEN } else { DIM })
                    .push(format!("{:>3}  ", i + 1), DIM)
                    .push(l.display(), FG)
                    .push(format!("   {}{}{}", l.note, size, tag), DIM),
            );
        }
    }
    v
}

fn toggle(left: &mut [Leftover], spec: &str) {
    for part in spec.split([',', ' ']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
            for i in a..=b {
                if let Some(l) = left.get_mut(i.wrapping_sub(1)) {
                    l.checked = !l.checked;
                }
            }
        }
    }
}

fn review_and_clean(title: &str, p: Option<&Program>, mut left: Vec<Leftover>, o: &Opts) -> i32 {
    group_order(&mut left);
    if left.is_empty() {
        say("Nessun residuo trovato: rimosso completamente.", GREEN);
        if let Some(p) = p {
            clean::add_history(history_for(p, &CleanResult::default(), None, "Rimosso, nessun residuo"));
        }
        return 0;
    }
    loop {
        let sel: Vec<&Leftover> = left.iter().filter(|l| l.checked).collect();
        let size: u64 = sel.iter().map(|l| l.size).sum();
        println!();
        print_lines(&leftover_lines(&left));
        say(format!("\n{} residui trovati, {} selezionati ({} su disco).", left.len(), sel.len(), human_size(size)), FG);
        if o.yes {
            break;
        }
        let r = ask("Invio = elimina i selezionati · numeri (es. 2,5-7) = cambia selezione · t = tutti · n = nessuno · q = esci senza eliminare\n> ").to_lowercase();
        match r.as_str() {
            "" => break,
            "q" => {
                if let Some(p) = p {
                    clean::add_history(history_for(p, &CleanResult::default(), None, "Residui lasciati"));
                }
                say("Nessun residuo eliminato.", DIM);
                return 0;
            }
            "t" => left.iter_mut().for_each(|l| l.checked = true),
            "n" => left.iter_mut().for_each(|l| l.checked = false),
            spec => toggle(&mut left, spec),
        }
    }
    let chosen: Vec<Leftover> = left.into_iter().filter(|l| l.checked).collect();
    if chosen.is_empty() {
        say("Nessun elemento selezionato.", DIM);
        return 0;
    }
    let mut bid = None;
    let mut chosen = chosen;
    if o.backup {
        let b = clean::make_backup(title, &chosen, |s| {
            print!("\r  {}", pad(s, 90));
            let _ = std::io::stdout().flush();
        });
        println!("\r  {}", pad(&format!("Backup salvato: {}", b.id), 90));
        // never delete what could not be copied first
        let missing = clean::not_backed_up(&b);
        for m in &missing {
            say(format!("Copia non riuscita, elemento lasciato al suo posto: {}", m.display()), YELLOW);
        }
        chosen.retain(|c| !missing.iter().any(|m| m.kind == c.kind && m.hive == c.hive && m.path == c.path && m.value == c.value));
        bid = Some(b.id);
    }
    let r = clean::clean(&chosen, o.recycle, |s| {
        print!("\r  {}", pad(s, 90));
        let _ = std::io::stdout().flush();
    });
    println!("\r  {}", pad("Pulizia completata.", 90));
    let (f, g, t, s, size) = clean::summarize(&r);
    say(format!("Rimossi: {f} file/cartelle ({}), {g} voci di registro, {t} attività, {s} servizi.", human_size(size)), GREEN);
    if !r.on_reboot.is_empty() {
        say(format!("{} elementi in uso verranno eliminati al prossimo riavvio.", r.on_reboot.len()), YELLOW);
    }
    for (l, e) in &r.failed {
        say(format!("Non rimosso: {} — {}", l.display(), e), RED);
    }
    if let Some(b) = &bid {
        say(format!("Per annullare: sgombro ripristina {b}"), DIM);
    }
    match p {
        Some(p) => clean::add_history(history_for(p, &r, bid, if r.failed.is_empty() { "Rimosso completamente" } else { "Rimosso, alcuni residui bloccati" })),
        None => clean::add_history(HistoryEntry {
            date: now_stamp(), program: title.into(), version: String::new(), publisher: String::new(),
            files: f, registry: g, tasks: t, services: s, on_reboot: r.on_reboot.len(), failed: r.failed.len(),
            freed: size, backup: bid, status: "Modifiche registrate rimosse".into(),
        }),
    }
    if r.failed.is_empty() { 0 } else { 3 }
}

fn history_for(p: &Program, r: &CleanResult, backup: Option<String>, status: &str) -> HistoryEntry {
    let (f, g, t, s, size) = clean::summarize(r);
    HistoryEntry {
        date: now_stamp(), program: p.name.clone(), version: p.version.clone(), publisher: p.publisher.clone(),
        files: f, registry: g, tasks: t, services: s, on_reboot: r.on_reboot.len(), failed: r.failed.len(),
        freed: size + p.size_kb * 1024, backup, status: status.into(),
    }
}

/// Read-only: what would be left (or is left) for a program. Nothing is deleted.
fn cmd_scan(a: &Args) -> i32 {
    let Some((p, all)) = pick(a) else { return 1 };
    let fp = scan::fingerprint(&p, &all);
    let mut left = if a.has(&["json"]) {
        scan::scan_leftovers(&fp, true, |_| {}).0
    } else {
        say(format!("Scansione di sola lettura per {} (nulla viene cancellato)", p.name), GREEN);
        deep_scan(&fp, true)
    };
    add_logged_items(&p, &fp, &mut left);
    if a.has(&["json"]) {
        println!("{}", serde_json::to_string_pretty(&left).unwrap_or_default());
        return 0;
    }
    group_order(&mut left);
    if programs::still_installed(&p) {
        say("Il programma è ancora installato: l'elenco include i suoi file attuali.", DIM);
    }
    print_lines(&leftover_lines(&left));
    let size: u64 = left.iter().map(|l| l.size).sum();
    say(format!("\n{} elementi · {} su disco.", left.len(), human_size(size)), FG);
    0
}

// ------------------------------------------------------------------ monitor

fn cmd_monitor(a: &Args) -> i32 {
    match a.pos.first().map(|s| s.to_lowercase()).as_deref() {
        Some("avvia") | Some("start") => {
            if monitor::daemon_status().is_some() {
                say("Il monitor è già attivo.", GREEN);
            } else if monitor::start_daemon() {
                say("Monitor avviato in sottofondo: sta fotografando il sistema (può richiedere qualche minuto).", GREEN);
                say("Da ora ogni installazione verrà registrata. Stato: sgombro monitor stato", DIM);
            } else {
                say("Avvio non riuscito.", RED);
                return 1;
            }
        }
        Some("ferma") | Some("stop") => {
            monitor::stop_daemon();
            say("Il monitor si fermerà entro pochi secondi.", GREEN);
        }
        Some("esegui") | Some("run") => {
            say("Monitor in primo piano (Ctrl+C per uscire)…", DIM);
            monitor::run_daemon_here();
        }
        Some("prova") | Some("test") => {
            say("Misuro l'istantanea del sistema usata dal monitor (sola lettura)…", DIM);
            let t = Instant::now();
            let s = monitor::take_snapshot(&|| false);
            say(format!("{} chiavi di registro, {} valori controllati, {} file e cartelle, {} programmi in {:.1} s.", s.keys.len(), s.values.len(), s.files.len(), s.uninstall.len(), t.elapsed().as_secs_f32()), GREEN);
        }
        Some("autoavvio-si") | Some("autostart-on") => match monitor::set_autostart(true) {
            Ok(()) => say("Il monitor partirà con Windows.", GREEN),
            Err(e) => say(format!("Errore: {e}"), RED),
        },
        Some("autoavvio-no") | Some("autostart-off") => match monitor::set_autostart(false) {
            Ok(()) => say("Avvio automatico disattivato.", GREEN),
            Err(e) => say(format!("Errore: {e}"), RED),
        },
        _ => print_lines(&monitor_status_lines()),
    }
    0
}

fn monitor_status_lines() -> Vec<Line> {
    let mut v = vec![];
    match monitor::daemon_status() {
        Some(d) => {
            v.push(Line::plain("● Monitor attivo", GREEN).push(format!("  (processo {}) · {}", d.pid, d.state), DIM));
            if !d.watching.is_empty() {
                v.push(Line::plain(format!("  Sto registrando: {}", d.watching), YELLOW));
            }
        }
        None => v.push(Line::plain("○ Monitor spento", DIM).push("  ·  avvialo con: sgombro monitor avvia", DIM)),
    }
    v.push(Line::plain(
        format!("  Avvio con Windows: {}", if monitor::autostart_enabled() { "sì" } else { "no" }),
        DIM,
    ));
    v.push(Line::plain(format!("  Installazioni registrate: {}", monitor::load_logs().len()), DIM));
    v
}

fn cmd_record(a: &Args) -> i32 {
    let Some(setup) = a.pos.first() else {
        say("Indica il file di installazione: sgombro registra C:\\percorso\\setup.exe", RED);
        return 1;
    };
    if !std::path::Path::new(setup).is_file() {
        say("File non trovato.", RED);
        return 1;
    }
    let never = || false;
    say("→ Fotografo il sistema prima dell'installazione (registro e cartelle dei programmi)…", DIM);
    let t = Instant::now();
    let before = monitor::take_snapshot(&never);
    say(format!("  Fatto in {} s: {} chiavi, {} file e cartelle.", t.elapsed().as_secs(), before.keys.len(), before.files.len()), DIM);
    let started = Instant::now();
    let (file, params) = if setup.to_lowercase().ends_with(".msi") { ("msiexec.exe".to_string(), format!("/i \"{setup}\"")) } else { (setup.clone(), String::new()) };
    say("→ Avvio l'installazione: completala nelle sue finestre.", GREEN);
    match shell_start(&file, &params, "open", false) {
        Some(h) => {
            let pid = process_id(h);
            while started.elapsed() < monitor::MONITOR_LIMIT {
                if wait_process(h, 1000) && descendants(pid).is_empty() {
                    break;
                }
            }
            close_handle(h);
        }
        None => {
            ask("Avvio non riuscito. Installa a mano, poi premi Invio… ");
        }
    }
    if !a.has(&["si", "yes"]) {
        ask("Se l'installazione ha aperto altre finestre, finiscile; poi premi Invio per confrontare il sistema… ");
    }
    say("→ Confronto il sistema prima e dopo…", DIM);
    let after = monitor::take_snapshot(&never);
    let name = std::path::Path::new(setup).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    let log = monitor::build_log(&before, &after, "Manuale", &name, started);
    monitor::save_log(&log);
    say(format!("Registrate {} modifiche per «{}».", log.items.len(), log.title()), GREEN);
    print_lines(&log_lines(&log, 25));
    0
}

fn log_lines(l: &monitor::InstallLog, max: usize) -> Vec<Line> {
    let mut v = vec![
        Line::plain(format!("  {}", l.title()), GREEN).push(format!("  ·  {} · {} · {} s", l.date, l.mode, l.duration_s), DIM),
        Line::plain(
            format!(
                "  {} file/cartelle · {} voci di registro · {} servizi · {} attività · {} avvio automatico · {} registrazioni COM",
                l.count(&[Kind::File, Kind::Folder]), l.count(&[Kind::RegKey, Kind::RegValue]),
                l.count(&[Kind::Service]), l.count(&[Kind::Task]), l.startup_count(), l.dll_count()
            ),
            DIM,
        ),
    ];
    if !l.location.is_empty() {
        v.push(Line::plain(format!("  Cartella: {}", l.location), DIM));
    }
    for i in l.items.iter().take(max) {
        v.push(Line::plain(format!("    {} ", pad(i.kind.label(), 20)), BLUE).push(i.display(), FG));
    }
    if l.items.len() > max {
        v.push(Line::plain(format!("    … altri {} (sgombro registro {})", l.items.len() - max, l.id), DIM));
    }
    v
}

fn find_log(a: &Args) -> Option<monitor::InstallLog> {
    let logs = monitor::load_logs();
    let q = a.pos.first()?;
    if let Ok(n) = q.parse::<usize>() {
        if n >= 1 && n <= logs.len() {
            return Some(logs[n - 1].clone());
        }
    }
    logs.into_iter().find(|l| l.id == *q || l.title().to_lowercase().contains(&q.to_lowercase()))
}

fn cmd_logs() -> i32 {
    let logs = monitor::load_logs();
    if logs.is_empty() {
        say("Nessuna installazione registrata. Avvia il monitor (sgombro monitor avvia) o usa sgombro registra <setup>.", DIM);
        return 0;
    }
    let installed: std::collections::HashSet<String> = programs::list_programs(true).iter().map(|p| p.id()).collect();
    for (i, l) in logs.iter().enumerate() {
        let gone = !l.programs.is_empty() && !l.programs.iter().any(|(_, id)| installed.contains(id));
        print_lines(&[Line::plain(format!("  {:>3}  ", i + 1), DIM)
            .push(pad(&l.title(), 40), FG)
            .push(format!("  {}  {} elementi  {}", l.date, l.items.len(), l.mode), DIM)
            .push(if gone { "  · disinstallato: puoi ripulire con pulisci-registro" } else { "" }.to_string(), YELLOW)]);
    }
    0
}

fn cmd_log(a: &Args) -> i32 {
    let Some(l) = find_log(a) else {
        say("Registro non trovato: vedi «sgombro registri».", RED);
        return 1;
    };
    print_lines(&log_lines(&l, usize::MAX));
    0
}

fn cmd_clean_log(a: &Args) -> i32 {
    let Some(l) = find_log(a) else {
        say("Registro non trovato: vedi «sgombro registri».", RED);
        return 1;
    };
    // pre-tick only what belongs to the recorded program (folder or name); the rest stays for review
    let mut names: Vec<String> = vec![];
    for (n, _) in &l.programs {
        names.push(n.clone());
        names.push(scan::name_without_version(n));
    }
    if let Some(last) = std::path::Path::new(&l.location).file_name() {
        names.push(last.to_string_lossy().to_string());
    }
    names.retain(|n| n.chars().count() >= 4);
    let fp = scan::Fingerprint {
        program: Program { name: l.title(), ..Default::default() },
        folder: (!l.location.is_empty()).then(|| l.location.clone()),
        shared_with: vec![],
        names,
        publisher: scan::publisher_folder(&l.publisher),
        exes: vec![],
    };
    let mut items: Vec<Leftover> = l.items.iter().filter(|i| i.exists()).cloned().collect();
    for it in items.iter_mut() {
        it.checked = scan::related_to(&fp, &it.path) || (!it.value.is_empty() && scan::related_to(&fp, &it.value));
    }
    say(format!("Modifiche create da «{}» ancora presenti: {}", l.title(), items.len()), GREEN);
    if items.iter().any(|i| !i.checked) {
        say("Gli elementi non spuntati non sembrano legati al programma: spuntali solo se sei sicuro.", DIM);
    }
    review_and_clean(&l.title(), None, items, &opts(a))
}

// ------------------------------------------------------------------ backups / history

fn cmd_backups() -> i32 {
    let b = clean::list_backups();
    if b.is_empty() {
        say("Nessun backup.", DIM);
        return 0;
    }
    for (i, x) in b.iter().enumerate() {
        print_lines(&[Line::plain(format!("  {:>3}  ", i + 1), DIM)
            .push(pad(&x.program, 36), FG)
            .push(format!("  {}  {} elementi  {}{}", x.date, x.items.len(), human_size(clean::backup_size(x)), if x.restored { "  · già ripristinato" } else { "" }), DIM)]);
    }
    say(format!("Cartella: {}", clean::backups_dir().display()), DIM);
    0
}

fn find_backup(a: &Args) -> Option<clean::Backup> {
    let all = clean::list_backups();
    let q = a.pos.first()?;
    if let Ok(n) = q.parse::<usize>() {
        if n >= 1 && n <= all.len() {
            return Some(all[n - 1].clone());
        }
    }
    all.into_iter().find(|b| b.id == *q)
}

fn cmd_restore(a: &Args) -> i32 {
    let Some(b) = find_backup(a) else {
        say("Backup non trovato: vedi «sgombro backup».", RED);
        return 1;
    };
    say(format!("Ripristino di {} elementi di «{}» (salvati il {}).", b.items.len(), b.program, b.date), GREEN);
    if !a.has(&["si", "yes"]) && ask("Procedere? [s/N] ").to_lowercase() != "s" {
        return 1;
    }
    let (ok, errs) = clean::restore(&b);
    say(format!("Ripristinati {ok} elementi."), GREEN);
    for e in errs {
        say(format!("Errore: {e}"), RED);
    }
    0
}

fn cmd_delete_backup(a: &Args) -> i32 {
    let Some(b) = find_backup(a) else {
        say("Backup non trovato.", RED);
        return 1;
    };
    clean::delete_backup(&b);
    say(format!("Backup «{}» eliminato.", b.id), GREEN);
    0
}

fn cmd_history() -> i32 {
    let h = clean::load_history();
    if h.is_empty() {
        say("Cronologia vuota.", DIM);
        return 0;
    }
    let total: u64 = h.iter().map(|x| x.freed).sum();
    for x in &h {
        print_lines(&[Line::plain(format!("  {}  ", x.date), DIM)
            .push(pad(&format!("{} {}", x.program, x.version), 40), FG)
            .push(format!("  {} · file {} · registro {} · attività {} · servizi {} · {}", x.status, x.files, x.registry, x.tasks, x.services, human_size(x.freed)), DIM)]);
    }
    say(format!("{} disinstallazioni · {} recuperati.", h.len(), human_size(total)), GREEN);
    0
}

// ------------------------------------------------------------------ screenshot

/// Picture of a real session: help, the program list and the monitor state (read-only).
fn screenshot(path: &std::path::Path) {
    let mut lines = vec![Line::plain("PS C:\\> ", DIM).push("sgombro elenco", FG)];
    let rows: Vec<(usize, Program)> = programs::list_programs(false).into_iter().enumerate().map(|(i, p)| (i + 1, p)).collect();
    let mut l = list_lines(&rows);
    l.truncate(14);
    lines.extend(l);
    let total: u64 = rows.iter().map(|(_, p)| p.size_kb).sum();
    lines.push(Line::plain(format!("{} programmi · {} in totale. Disinstalla con: sgombro disinstalla <N.>", rows.len(), human_size(total * 1024)), DIM));
    lines.push(Line::default());
    lines.push(Line::plain("PS C:\\> ", DIM).push("sgombro monitor stato", FG));
    lines.extend(monitor_status_lines());
    lines.push(Line::default());
    lines.push(Line::plain("PS C:\\> ", DIM).push("sgombro aiuto", FG));
    lines.extend(help_lines().into_iter().skip(3).take(12));
    if let Err(e) = render::render(&lines, "sgombro — riga di comando", path) {
        eprintln!("screenshot non salvato: {e}");
        std::process::exit(1);
    }
}
