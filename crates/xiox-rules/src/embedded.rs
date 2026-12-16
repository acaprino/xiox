//! I cleaner CleanerML inglobati nell'eseguibile (cartella `cleaners/` alla
//! radice del progetto).

use crate::cleanerml::parse_cleaner;
use crate::model::{Cleaner, Env};

/// Nome e testo di ogni cleaner inglobato. Il gruppo con cui compare
/// nell'elenco lo dà [`group_of`] dal nome.
const CLEANERS: [(&str, &str); 127] = [
    ("ai_claude_code", include_str!("../../../cleaners/ai_claude_code.xml")),
    ("ai_codex", include_str!("../../../cleaners/ai_codex.xml")),
    ("ai_gemini_cli", include_str!("../../../cleaners/ai_gemini_cli.xml")),
    ("ai_opencode", include_str!("../../../cleaners/ai_opencode.xml")),
    ("bbag_cargo", include_str!("../../../cleaners/bbag_cargo.xml")),
    ("bbag_go", include_str!("../../../cleaners/bbag_go.xml")),
    ("bbag_jetbrains", include_str!("../../../cleaners/bbag_jetbrains.xml")),
    ("bbag_npm", include_str!("../../../cleaners/bbag_npm.xml")),
    ("bbag_pip", include_str!("../../../cleaners/bbag_pip.xml")),
    ("bbag_shader", include_str!("../../../cleaners/bbag_shader.xml")),
    ("android", include_str!("../../../cleaners/android.xml")),
    ("bazel", include_str!("../../../cleaners/bazel.xml")),
    ("bruno", include_str!("../../../cleaners/bruno.xml")),
    ("bun", include_str!("../../../cleaners/bun.xml")),
    ("bundler", include_str!("../../../cleaners/bundler.xml")),
    ("cabal", include_str!("../../../cleaners/cabal.xml")),
    ("camoufox", include_str!("../../../cleaners/camoufox.xml")),
    ("ccache", include_str!("../../../cleaners/ccache.xml")),
    ("claude_desktop", include_str!("../../../cleaners/claude_desktop.xml")),
    ("composer", include_str!("../../../cleaners/composer.xml")),
    ("conan", include_str!("../../../cleaners/conan.xml")),
    ("conda", include_str!("../../../cleaners/conda.xml")),
    ("cypress", include_str!("../../../cleaners/cypress.xml")),
    ("deno", include_str!("../../../cleaners/deno.xml")),
    ("docker_desktop", include_str!("../../../cleaners/docker_desktop.xml")),
    ("dotnet_bundle", include_str!("../../../cleaners/dotnet_bundle.xml")),
    ("electron", include_str!("../../../cleaners/electron.xml")),
    ("firebase", include_str!("../../../cleaners/firebase.xml")),
    ("gcloud", include_str!("../../../cleaners/gcloud.xml")),
    ("github_desktop", include_str!("../../../cleaners/github_desktop.xml")),
    ("gitkraken", include_str!("../../../cleaners/gitkraken.xml")),
    ("gradle", include_str!("../../../cleaners/gradle.xml")),
    ("hex", include_str!("../../../cleaners/hex.xml")),
    ("huggingface", include_str!("../../../cleaners/huggingface.xml")),
    ("insomnia", include_str!("../../../cleaners/insomnia.xml")),
    ("jan_ai", include_str!("../../../cleaners/jan_ai.xml")),
    ("julia", include_str!("../../../cleaners/julia.xml")),
    ("keras", include_str!("../../../cleaners/keras.xml")),
    ("kotlin_native", include_str!("../../../cleaners/kotlin_native.xml")),
    ("kubectl", include_str!("../../../cleaners/kubectl.xml")),
    ("lm_studio", include_str!("../../../cleaners/lm_studio.xml")),
    ("maven", include_str!("../../../cleaners/maven.xml")),
    ("minikube", include_str!("../../../cleaners/minikube.xml")),
    ("mise", include_str!("../../../cleaners/mise.xml")),
    ("mongodb_compass", include_str!("../../../cleaners/mongodb_compass.xml")),
    ("nuget", include_str!("../../../cleaners/nuget.xml")),
    ("nx_turbo", include_str!("../../../cleaners/nx_turbo.xml")),
    ("ollama", include_str!("../../../cleaners/ollama.xml")),
    ("pipenv", include_str!("../../../cleaners/pipenv.xml")),
    ("platformio", include_str!("../../../cleaners/platformio.xml")),
    ("playwright", include_str!("../../../cleaners/playwright.xml")),
    ("pnpm", include_str!("../../../cleaners/pnpm.xml")),
    ("podman_desktop", include_str!("../../../cleaners/podman_desktop.xml")),
    ("poetry", include_str!("../../../cleaners/poetry.xml")),
    ("postman", include_str!("../../../cleaners/postman.xml")),
    ("precommit", include_str!("../../../cleaners/precommit.xml")),
    ("pub", include_str!("../../../cleaners/pub.xml")),
    ("puppeteer", include_str!("../../../cleaners/puppeteer.xml")),
    ("pyenv", include_str!("../../../cleaners/pyenv.xml")),
    ("pytest", include_str!("../../../cleaners/pytest.xml")),
    ("pytorch", include_str!("../../../cleaners/pytorch.xml")),
    ("rustup", include_str!("../../../cleaners/rustup.xml")),
    ("sbt", include_str!("../../../cleaners/sbt.xml")),
    ("scoop", include_str!("../../../cleaners/scoop.xml")),
    ("sublime_text", include_str!("../../../cleaners/sublime_text.xml")),
    ("terraform", include_str!("../../../cleaners/terraform.xml")),
    ("uv", include_str!("../../../cleaners/uv.xml")),
    ("vagrant", include_str!("../../../cleaners/vagrant.xml")),
    ("vcpkg", include_str!("../../../cleaners/vcpkg.xml")),
    ("virtualenv", include_str!("../../../cleaners/virtualenv.xml")),
    ("visualstudio", include_str!("../../../cleaners/visualstudio.xml")),
    ("vscode", include_str!("../../../cleaners/vscode.xml")),
    ("warp_terminal", include_str!("../../../cleaners/warp_terminal.xml")),
    ("yarn", include_str!("../../../cleaners/yarn.xml")),
    ("zed", include_str!("../../../cleaners/zed.xml")),
    ("zig", include_str!("../../../cleaners/zig.xml")),
    ("windows_extra", include_str!("../../../cleaners/windows_extra.xml")),
    ("safari", include_str!("../../../cleaners/safari.xml")),
    ("arc_browser", include_str!("../../../cleaners/arc_browser.xml")),
    ("zen_browser", include_str!("../../../cleaners/zen_browser.xml")),
    ("adobe_cache", include_str!("../../../cleaners/adobe_cache.xml")),
    ("artcraft", include_str!("../../../cleaners/artcraft.xml")),
    ("battlenet", include_str!("../../../cleaners/battlenet.xml")),
    ("bitwarden", include_str!("../../../cleaners/bitwarden.xml")),
    ("blender", include_str!("../../../cleaners/blender.xml")),
    ("canva", include_str!("../../../cleaners/canva.xml")),
    ("capcut", include_str!("../../../cleaners/capcut.xml")),
    ("clickup", include_str!("../../../cleaners/clickup.xml")),
    ("davinci_resolve", include_str!("../../../cleaners/davinci_resolve.xml")),
    ("discord", include_str!("../../../cleaners/discord.xml")),
    ("dropbox", include_str!("../../../cleaners/dropbox.xml")),
    ("ea_app", include_str!("../../../cleaners/ea_app.xml")),
    ("epic_games", include_str!("../../../cleaners/epic_games.xml")),
    ("figma", include_str!("../../../cleaners/figma.xml")),
    ("gimp", include_str!("../../../cleaners/gimp.xml")),
    ("gog_galaxy", include_str!("../../../cleaners/gog_galaxy.xml")),
    ("google_drive", include_str!("../../../cleaners/google_drive.xml")),
    ("linear", include_str!("../../../cleaners/linear.xml")),
    ("logseq", include_str!("../../../cleaners/logseq.xml")),
    ("loom", include_str!("../../../cleaners/loom.xml")),
    ("minecraft", include_str!("../../../cleaners/minecraft.xml")),
    ("miro", include_str!("../../../cleaners/miro.xml")),
    ("notion", include_str!("../../../cleaners/notion.xml")),
    ("obs_studio", include_str!("../../../cleaners/obs_studio.xml")),
    ("obsidian", include_str!("../../../cleaners/obsidian.xml")),
    ("office_cache", include_str!("../../../cleaners/office_cache.xml")),
    ("onedrive", include_str!("../../../cleaners/onedrive.xml")),
    ("outlook_new", include_str!("../../../cleaners/outlook_new.xml")),
    ("plex", include_str!("../../../cleaners/plex.xml")),
    ("riot_client", include_str!("../../../cleaners/riot_client.xml")),
    ("roblox", include_str!("../../../cleaners/roblox.xml")),
    ("signal", include_str!("../../../cleaners/signal.xml")),
    ("slack", include_str!("../../../cleaners/slack.xml")),
    ("spark_desktop", include_str!("../../../cleaners/spark_desktop.xml")),
    ("spotify", include_str!("../../../cleaners/spotify.xml")),
    ("steam", include_str!("../../../cleaners/steam.xml")),
    ("teams", include_str!("../../../cleaners/teams.xml")),
    ("telegram", include_str!("../../../cleaners/telegram.xml")),
    ("thunderbird", include_str!("../../../cleaners/thunderbird.xml")),
    ("todoist", include_str!("../../../cleaners/todoist.xml")),
    ("ubisoft_connect", include_str!("../../../cleaners/ubisoft_connect.xml")),
    ("vlc", include_str!("../../../cleaners/vlc.xml")),
    ("zoom", include_str!("../../../cleaners/zoom.xml")),
    ("chrome_cache", include_str!("../../../cleaners/chrome_cache.xml")),
    ("edge_cache", include_str!("../../../cleaners/edge_cache.xml")),
    ("brave_cache", include_str!("../../../cleaners/brave_cache.xml")),
    ("firefox_cache", include_str!("../../../cleaners/firefox_cache.xml")),
];

/// Gruppo di un cleaner inglobato, dal nome: le voci di Windows, i browser e
/// le app comuni hanno un gruppo proprio, tutti gli altri sono “Development & AI”
/// (il gruppo che `parse_cleaner` assegna).
fn group_of(name: &str) -> Option<&'static str> {
    match name {
        "windows_extra" | "bbag_shader" => Some("Windows"),
        "chrome_cache" | "edge_cache" | "brave_cache" | "firefox_cache" | "safari" | "arc_browser" | "zen_browser" | "thunderbird" => Some("Browser"),
        "adobe_cache"
        | "artcraft"
        | "battlenet"
        | "bitwarden"
        | "blender"
        | "canva"
        | "capcut"
        | "clickup"
        | "davinci_resolve"
        | "discord"
        | "dropbox"
        | "ea_app"
        | "epic_games"
        | "figma"
        | "gimp"
        | "gog_galaxy"
        | "google_drive"
        | "linear"
        | "logseq"
        | "loom"
        | "minecraft"
        | "miro"
        | "notion"
        | "obs_studio"
        | "obsidian"
        | "office_cache"
        | "onedrive"
        | "outlook_new"
        | "plex"
        | "riot_client"
        | "roblox"
        | "signal"
        | "slack"
        | "spark_desktop"
        | "spotify"
        | "steam"
        | "teams"
        | "telegram"
        | "todoist"
        | "ubisoft_connect"
        | "vlc"
        | "zoom" => Some("Apps"),
        _ => None,
    }
}

/// Legge i cleaner inglobati. Un XML che non si legge dà un avviso e non
/// ferma gli altri.
pub fn embedded(env: &Env) -> (Vec<Cleaner>, Vec<String>) {
    let mut cleaners = Vec::new();
    let mut warnings = Vec::new();
    for (name, xml) in CLEANERS {
        match parse_cleaner(xml, name, env) {
            Ok(mut c) => {
                if let Some(group) = group_of(name) {
                    c.group = group.to_string();
                }
                cleaners.push(c);
            }
            Err(e) => warnings.push(format!("embedded cleaner {name}: {e}")),
        }
    }
    (cleaners, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::blocking;
    use std::collections::HashMap;

    fn load() -> (Vec<Cleaner>, Vec<String>) {
        // Senza `LocalAppData` l'opzione JetBrains (che usa un `<var>`) sparirebbe:
        // si passa un ambiente finto completo.
        let env = Env(HashMap::from([
            ("userprofile".to_string(), r"C:\Users\t".to_string()),
            ("localappdata".to_string(), r"C:\Users\t\AppData\Local".to_string()),
            ("locallowappdata".to_string(), r"C:\Users\t\AppData\LocalLow".to_string()),
            ("temp".to_string(), r"C:\Users\t\AppData\Local\Temp".to_string()),
            ("username".to_string(), "t".to_string()),
            ("appdata".to_string(), r"C:\Users\t\AppData\Roaming".to_string()),
            ("programdata".to_string(), r"C:\ProgramData".to_string()),
            ("programfiles".to_string(), r"C:\Program Files".to_string()),
        ]));
        embedded(&env)
    }

    /// Ogni testo visibile (etichette, descrizioni, avvisi) di ogni cleaner.
    fn all_texts(cleaners: &[Cleaner]) -> Vec<String> {
        let mut out = Vec::new();
        for c in cleaners {
            out.push(c.label.clone());
            out.push(c.description.clone());
            for o in &c.options {
                out.push(o.label.clone());
                out.push(o.description.clone());
                out.extend(o.warning.clone());
            }
        }
        out
    }

    #[test]
    fn all_embedded_cleaners_parse() {
        let (cleaners, warnings) = load();
        assert_eq!(cleaners.len(), CLEANERS.len());
        assert_eq!(cleaners.len(), 127);
        assert!(warnings.is_empty(), "avvisi: {warnings:?}");
        for c in &cleaners {
            let want = group_of(&c.id).unwrap_or("Development & AI");
            assert_eq!(c.group, want, "gruppo di {}", c.id);
        }
        assert!(cleaners.iter().any(|c| c.id == "windows_extra"));
        assert!(cleaners.iter().any(|c| c.id == "safari"));
    }

    #[test]
    fn no_label_has_the_old_prefix_or_missing_accents() {
        let (cleaners, _) = load();
        for c in &cleaners {
            assert!(!c.label.starts_with("AGG"), "prefisso nel cleaner {}", c.id);
            for o in &c.options {
                assert!(!o.label.starts_with("AGG"), "prefisso nell'opzione {}", o.id);
            }
        }
        for t in all_texts(&cleaners) {
            for bad in ["sara piu", "possibilita", "puo ", "e stato"] {
                assert!(!t.contains(bad), "«{bad}» in «{t}»");
            }
        }
    }

    #[test]
    fn no_text_mentions_the_donor_project() {
        let (cleaners, _) = load();
        for t in all_texts(&cleaners) {
            assert!(!t.to_lowercase().contains("bleachbit"), "«{t}»");
        }
        for (name, xml) in CLEANERS {
            assert!(!xml.to_lowercase().contains("bleachbit"), "{name}");
        }
    }

    #[test]
    fn embedded_xml_have_no_italian_leftovers() {
        let (cleaners, _) = load();
        for t in all_texts(&cleaners) {
            let low = t.to_lowercase();
            for bad in ["cartella", "rimuove", "elimina", "riscaric", "cache di ", "pulisci", "chiudi "] {
                assert!(!low.contains(bad), "«{bad}» in «{t}»");
            }
        }
    }

    #[test]
    fn no_embedded_action_is_blocked_by_guard() {
        let env = Env(HashMap::from([
            ("userprofile".to_string(), r"C:\Users\t".to_string()),
            ("localappdata".to_string(), r"C:\Users\t\AppData\Local".to_string()),
            ("locallowappdata".to_string(), r"C:\Users\t\AppData\LocalLow".to_string()),
            ("temp".to_string(), r"C:\Users\t\AppData\Local\Temp".to_string()),
            ("username".to_string(), "t".to_string()),
            ("appdata".to_string(), r"C:\Users\t\AppData\Roaming".to_string()),
            ("programdata".to_string(), r"C:\ProgramData".to_string()),
            ("programfiles".to_string(), r"C:\Program Files".to_string()),
            ("systemdrive".to_string(), "C:".to_string()),
        ]));
        let guard = crate::guard::Guard::new(&env);
        let (cleaners, _) = embedded(&env);
        for c in &cleaners {
            for o in &c.options {
                for a in &o.actions {
                    if let crate::model::Action::Files { path, .. } = a {
                        for expanded in crate::expand::expand(path, &env) {
                            assert!(
                                guard.protected(&expanded).is_none(),
                                "{}/{} blocked by guard: {} ({:?})",
                                c.id,
                                o.id,
                                expanded.display(),
                                guard.protected(&expanded)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn offline_browser_rules_only_collect_cache_files() {
        let temp = tempfile::tempdir().unwrap();
        let local = temp.path().canonicalize().unwrap();
        let env = Env(HashMap::from([("localappdata".into(), local.to_string_lossy().trim_start_matches(r"\\?\").into())]));
        let (cleaners, _) = embedded(&env);
        for (id, root, cache, exe) in [
            ("chrome_cache", r"Google\Chrome\User Data\Default", r"Cache\Cache_Data", "chrome.exe"),
            ("edge_cache", r"Microsoft\Edge\User Data\Profile 1", "Code Cache", "msedge.exe"),
            ("brave_cache", r"BraveSoftware\Brave-Browser\User Data\Default", "GPUCache", "brave.exe"),
            ("firefox_cache", r"Mozilla\Firefox\Profiles\work", "cache2", "firefox.exe"),
        ] {
            let profile = local.join(root);
            std::fs::create_dir_all(profile.join(cache)).unwrap();
            std::fs::write(profile.join(cache).join("entry"), b"cache").unwrap();
            for personal in ["History", "Cookies", "Login Data", "places.sqlite"] {
                std::fs::write(profile.join(personal), b"keep").unwrap();
            }
            let cleaner = cleaners.iter().find(|c| c.id == id).unwrap();
            let option = &cleaner.options[0];
            assert!(option.warning.is_some() && !option.default_on);
            assert!(!blocking(cleaner, option, &[exe.into()]).is_empty());
            let found = crate::collect(option, &env, &|_| false);
            assert_eq!(found.files.len(), 1, "{id}: {:?}", found.skipped_reasons);
            assert!(found.files[0].0.ends_with("entry"));
        }
    }

    #[test]
    fn every_option_is_off_by_default() {
        let (cleaners, _) = load();
        assert!(!cleaners.is_empty());
        for c in &cleaners {
            assert!(!c.options.is_empty(), "{} senza opzioni", c.id);
            for o in &c.options {
                assert!(!o.default_on, "{}/{} è acceso di default", c.id, o.id);
            }
        }
    }

    #[test]
    fn background_processes_leave_only_independent_options_available() {
        let (cleaners, _) = load();
        for (id, exe, free, gated) in [
            ("ai_claude_code", "claude.exe", "logs", "transcripts"),
            ("bbag_npm", "node.exe", "downloads", "npx"),
            ("vscode", "Code.exe", "logs", "cache"),
        ] {
            let c = cleaners.iter().find(|c| c.id == id).unwrap();
            let busy = |id| !blocking(c, c.options.iter().find(|o| o.id == id).unwrap(), &[exe.into()]).is_empty();
            assert!(!busy(free), "{id}");
            assert!(busy(gated), "{id}");
        }
    }

    /// Codex keeps a daemon running in the background. Only the options that need Codex closed
    /// wait for it: the cache, the logs and the archived sessions do not.
    #[test]
    fn codex_cleaner_blocks_only_what_needs_codex_closed() {
        let (cleaners, _) = load();
        let c = cleaners.iter().find(|c| c.id == "ai_codex").expect("cleaner ai_codex");
        assert!(c.running.is_empty());
        let gated: Vec<&str> = c
            .options
            .iter()
            .filter(|o| !blocking(c, o, &["Codex.exe".to_string()]).is_empty())
            .map(|o| o.id.as_str())
            .collect();
        assert_eq!(gated, ["temp", "history", "sessions", "session_index", "log_db"]);
    }

    /// I primi 10 file (quelli di partenza, tolto il duplicato `bbag_crash`)
    /// hanno solo le opzioni indicate: i testi corretti non tolgono opzioni né
    /// azioni, e le aggiunte (codex, cargo, go, npm, shader) sono contate qui.
    #[test]
    fn xml_structure_unchanged() {
        let expected: [(&str, usize, usize, &[&str]); 10] = [
            ("ai_claude_code", 7, 17, &[]),
            ("ai_codex", 8, 10, &["temp"]),
            ("ai_gemini_cli", 4, 5, &[]),
            ("ai_opencode", 3, 3, &[]),
            ("bbag_cargo", 5, 5, &[]),
            ("bbag_go", 2, 2, &["build"]),
            ("bbag_jetbrains", 1, 1, &[]),
            ("bbag_npm", 4, 6, &[]),
            ("bbag_pip", 1, 3, &[]),
            ("bbag_shader", 5, 14, &["intel"]),
        ];
        for ((name, xml), (want, options, actions, ids)) in CLEANERS.iter().take(10).zip(expected) {
            assert_eq!(*name, want);
            let doc = roxmltree::Document::parse(xml).unwrap();
            let count = |tag: &str| doc.descendants().filter(|n| n.has_tag_name(tag)).count();
            assert_eq!(count("option"), options, "{name}: opzioni");
            assert_eq!(count("action"), actions, "{name}: azioni");
            let got: Vec<&str> = doc
                .descendants()
                .filter(|n| n.has_tag_name("option"))
                .filter_map(|n| n.attribute("id"))
                .collect();
            for id in ids {
                assert!(got.contains(id), "{name}: manca l'opzione {id}");
            }
        }
    }

    #[test]
    fn reviewed_wording() {
        let all: String = CLEANERS.iter().map(|(_, x)| *x).collect();
        for bad in [
            "incollature",
            "Perdi ricerca",
            "Trascrizioni sessioni",
            "Checkpoint snapshot",
            "sessioni legacy",
            "Log applicazione",
            "Distrugge dati",
            "a supporto tecnico",
            "al successivo build",
            "Cache di build",
        ] {
            assert!(!all.contains(bad), "testo da correggere ancora presente: «{bad}»");
        }
    }
}
