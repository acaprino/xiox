//! DiskSage 0.8B Q4_K_M, using the author's ChatML template and numbered observations.
//! The subprocess gets no file names from the scan and has no access to Cleanup actions.
use crate::cleanup::cache_files::local_metadata;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const INSTALL: &str = "DiskSage is unavailable. Run scripts/install-disksage.ps1 from the Xiox repository, then analyze again.";
const INVALID: &str = "DiskSage returned an invalid review. No suggestion was added for that group.";
const IDS: [&str; 3] = ["e1", "e2", "e3"];
const CHECKS: [&str; 6] = ["usage", "contents", "vcs", "references", "duplicates", "owner"];
const MAX_OUTPUT: usize = 8192;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Decision {
    Keep,
    Candidate,
    Unused,
    Investigate,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Check {
    Usage,
    Contents,
    Vcs,
    References,
    Duplicates,
    Owner,
}

impl Check {
    pub fn label(self) -> &'static str {
        match self {
            Self::Usage => "active use",
            Self::Contents => "contents",
            Self::Vcs => "version history",
            Self::References => "references",
            Self::Duplicates => "other copies",
            Self::Owner => "ownership",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(super) struct Verdict {
    pub decision: Decision,
    pub checks: Vec<Check>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    decision: Decision,
    reason: String,
    evidence: Vec<String>,
    checks: Vec<Check>,
}

fn schema() -> String {
    let choices = ["keep", "investigate", "candidate", "unused"].map(|decision| {
        let investigate = decision == "investigate";
        json!({
            "type":"object", "required":["decision","reason","evidence","checks"],
            "additionalProperties": false,
            "properties": {
                "decision":{"type":"string","const":decision},
                "reason":{"type":"string","minLength":1,"maxLength":600},
                "evidence":{"type":"array","minItems":1,"items":{"type":"string","enum":IDS}},
                "checks":{"type":"array","minItems":usize::from(investigate),
                          "maxItems":if investigate { CHECKS.len() } else { 0 },
                          "items":{"type":"string","enum":CHECKS}}
            }
        })
    });
    json!({"oneOf":choices}).to_string()
}

pub(super) fn parse(text: &str) -> Result<Verdict, String> {
    let text = text.trim();
    let json = text.strip_suffix("[end of text]").unwrap_or(text).trim_end();
    let answer: Answer = serde_json::from_str(json).map_err(|_| INVALID)?;
    if answer.reason.trim().is_empty()
        || answer.reason.chars().count() > 600
        || answer.evidence.is_empty()
        || answer.evidence.iter().any(|id| !IDS.contains(&id.as_str()))
        || (answer.decision == Decision::Investigate) == answer.checks.is_empty()
        || answer.checks.len() > CHECKS.len()
    {
        return Err(INVALID.into());
    }
    // A plausible explanation can still invent checks. Only closed enums cross this boundary.
    Ok(Verdict { decision: answer.decision, checks: answer.checks })
}

pub(super) struct Model {
    root: PathBuf,
    executable: PathBuf,
    weights: PathBuf,
    template: String,
}

impl Model {
    pub fn open() -> Result<Self, String> {
        if crate::sys::is_admin() {
            return Err("Run Xiox without administrator rights to use the per-user DiskSage installation.".into());
        }
        let root = crate::sysclean::local_app_data_dir().ok_or(INSTALL)?
            .join(xiox_model::APP_DIR).join("DiskSage");
        let executable = root.join("cpu").join("llama-completion.exe");
        let weights = root.join("DiskSage-0.8B-Q4_K_M.gguf");
        let prompt = root.join("prompt-template.txt");
        if !local_metadata(&executable).is_some_and(|m| m.is_file())
            || !local_metadata(&weights).is_some_and(|m| m.is_file() && m.len() == 529_296_992)
            || !local_metadata(&prompt).is_some_and(|m| m.is_file() && m.len() <= 4096)
        {
            return Err(INSTALL.into());
        }
        let template = std::fs::read_to_string(prompt).map_err(|_| INSTALL)?;
        if template.matches("__CLEANER_PACKET__").count() != 1 {
            return Err(INSTALL.into());
        }
        Ok(Self { root, executable, weights, template })
    }

    pub fn cache_path(&self) -> PathBuf {
        self.root.join("reviews-v1.json")
    }

    pub fn infer(&self, packet: &str, cancel: &AtomicBool, deadline: Instant) -> Result<Verdict, String> {
        const TIMEOUT: &str = "DiskSage reached its time limit. Some groups were skipped.";
        const FAILED: &str = "The local DiskSage runtime failed. Check the CPU installation.";
        if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return Err(TIMEOUT.into());
        }
        let mut command = Command::new(&self.executable);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("LLAMA_") {
                command.env_remove(key);
            }
        }
        let mut child = command
            .creation_flags(0x0800_0000)
            .current_dir(&self.root)
            .args(["--offline", "--no-conversation", "--no-display-prompt", "--no-warmup",
                "--no-escape", "--simple-io", "--color", "off", "--verbosity", "0",
                "-ngl", "0", "-t", "6", "-c", "2048", "-n", "320", "--temp", "0"])
            .arg("-m").arg(&self.weights)
            .arg("-j").arg(schema())
            .arg("-p").arg(self.template.replace("__CLEANER_PACKET__", packet))
            .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped())
            .spawn().map_err(|_| FAILED)?;

        let output = child.stdout.take().ok_or(FAILED)?;
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            output.take(MAX_OUTPUT as u64 + 1).read_to_string(&mut text)?;
            Ok::<_, std::io::Error>(text)
        });
        let result = loop {
            if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
                break Err(TIMEOUT);
            }
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break Ok(()),
                Ok(Some(_)) | Err(_) => break Err(FAILED),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            }
        };
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let output = reader.join().map_err(|_| FAILED)?;
        result?;
        let text = output.map_err(|_| INVALID)?;
        if text.len() > MAX_OUTPUT {
            return Err(INVALID.into());
        }
        parse(&text)
    }
}
