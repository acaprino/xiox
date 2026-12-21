//! One transient, authenticated CPU server per scan. No proxy, redirects or remote endpoints.
use crate::cleanup::cache_files::local_metadata;
use serde::Deserialize;
use serde_json::json;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use xiox_app::{prefs::Store, Cancel};

const INSTALL: &str = "EmbeddingGemma 2 is unavailable. Run scripts/install-embeddinggemma.ps1 and analyze again.";
const FAILED: &str = "EmbeddingGemma 2 could not run. Check the local CPU installation.";
const INVALID: &str = "EmbeddingGemma 2 returned invalid vectors. No similarity was inferred.";
pub(super) const STOPPED: &str = "The EmbeddingGemma comparison stopped early. Some suggestions may be missing.";
pub(super) const DIM: usize = 512;

pub(in crate::dev) struct Model {
    root: PathBuf,
    executable: PathBuf,
    weights: PathBuf,
}

impl Model {
    pub fn open() -> Result<Self, &'static str> {
        if crate::sys::is_admin() {
            return Err("Run Xiox without administrator rights to use the per-user EmbeddingGemma installation.");
        }
        let root = crate::sysclean::local_app_data_dir().ok_or(INSTALL)?
            .join(xiox_model::APP_DIR).join("EmbeddingGemma");
        let executable = root.join("cpu").join("llama-server.exe");
        let weights = root.join("EmbeddingGemma-2-Q4_K_S.gguf");
        if !local_metadata(&executable).is_some_and(|m| m.is_file())
            || !local_metadata(&weights).is_some_and(|m| m.is_file() && m.len() == 178_164_352)
        {
            return Err(INSTALL);
        }
        Ok(Self { root, executable, weights })
    }

    pub fn cache(&self) -> Store {
        Store::at(self.root.join("q4ks-512-v1.json"))
    }

    pub(super) fn start(&self, cancel: &Cancel, deadline: Instant) -> Result<Server, &'static str> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| FAILED)?;
        let addr = socket.local_addr().map_err(|_| FAILED)?;
        let mut guid = windows_sys::core::GUID::from_u128(0);
        // SAFETY: CoCreateGuid writes one GUID to the live stack slot.
        if unsafe { windows_sys::Win32::System::Com::CoCreateGuid(&mut guid) } != 0 {
            return Err(FAILED);
        }
        let key = format!("{:08x}{:04x}{:04x}{:016x}", guid.data1, guid.data2, guid.data3, u64::from_be_bytes(guid.data4));
        let mut command = Command::new(&self.executable);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().to_ascii_uppercase().starts_with("LLAMA_") {
                command.env_remove(name);
            }
        }
        command.current_dir(&self.root).creation_flags(0x0800_0000)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .env("LLAMA_API_KEY", &key)
            .args(["--offline", "--no-webui", "--host", "127.0.0.1", "--port"]).arg(addr.port().to_string())
            .args(["--embedding", "--pooling", "mean", "--no-cache-prompt", "-ngl", "0", "-np", "8",
                "-c", "8192", "-b", "1024", "-ub", "1024", "-t", "8", "-tb", "8", "--threads-http", "2",
                "--alias", "EmbeddingGemma-2", "-m"]).arg(&self.weights);
        drop(socket);
        let mut server = Server { child: command.spawn().map_err(|_| FAILED)?, addr, key };
        let ready_by = deadline.min(Instant::now() + Duration::from_secs(12));
        loop {
            server.check(cancel, ready_by)?;
            if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) {
                let (code, _) = server.request(stream, "GET /health", "", cancel, ready_by)?;
                match code {
                    200 => return Ok(server),
                    503 => (),
                    _ => return Err(FAILED),
                }
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }
}

pub(super) struct Server {
    child: Child,
    addr: SocketAddr,
    key: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn check(&mut self, cancel: &Cancel, deadline: Instant) -> Result<(), &'static str> {
        if cancel.is_cancelled() || Instant::now() >= deadline {
            return Err(STOPPED);
        }
        if self.child.try_wait().map_err(|_| FAILED)?.is_some() {
            return Err(FAILED);
        }
        Ok(())
    }

    fn request(&mut self, mut stream: TcpStream, method_path: &str, body: &str, cancel: &Cancel, deadline: Instant)
        -> Result<(u16, String), &'static str>
    {
        self.check(cancel, deadline)?;
        stream.set_write_timeout(Some(Duration::from_secs(1))).map_err(|_| FAILED)?;
        stream.set_read_timeout(Some(Duration::from_millis(150))).map_err(|_| FAILED)?;
        write!(stream, "{method_path} HTTP/1.0\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.addr, self.key, body.len()).map_err(|_| FAILED)?;
        let mut bytes = Vec::new();
        let mut buf = [0; 8192];
        loop {
            self.check(cancel, deadline)?;
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if bytes.len() + n <= 256 * 1024 => bytes.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => continue,
                _ => return Err(FAILED),
            }
        }
        let (header, body) = std::str::from_utf8(&bytes).map_err(|_| FAILED)?.split_once("\r\n\r\n").ok_or(FAILED)?;
        let code = header.split_whitespace().nth(1).and_then(|v| v.parse().ok()).ok_or(FAILED)?;
        Ok((code, body.to_owned()))
    }

    pub fn embed(&mut self, texts: &[&str], cancel: &Cancel, deadline: Instant) -> Result<Vec<Vec<f32>>, &'static str> {
        let body = json!({"model":"EmbeddingGemma-2","input":texts}).to_string();
        let stream = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500)).map_err(|_| FAILED)?;
        let (code, response) = self.request(stream, "POST /v1/embeddings", &body, cancel, deadline)?;
        if code != 200 { return Err(FAILED); }
        parse(&response, texts.len())
    }
}

#[derive(Deserialize)]
struct Batch {
    data: Vec<Output>,
}

#[derive(Deserialize)]
struct Output {
    index: usize,
    embedding: Vec<f32>,
}

fn parse(body: &str, count: usize) -> Result<Vec<Vec<f32>>, &'static str> {
    let mut batch: Batch = serde_json::from_str(body).map_err(|_| INVALID)?;
    if batch.data.len() != count { return Err(INVALID); }
    batch.data.sort_by_key(|r| r.index);
    batch.data.into_iter().enumerate().map(|(i, row)| {
        let mut v = row.embedding;
        if row.index != i || v.len() != 768 { return Err(INVALID); }
        v.truncate(DIM);
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if !norm.is_finite() || norm <= f32::EPSILON { return Err(INVALID); }
        v.iter_mut().for_each(|x| *x /= norm);
        Ok(v)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorders_truncates_and_normalizes_only_valid_batches() {
        let mut v = vec![0.0; 768];
        v[0] = 3.0;
        v[1] = 4.0;
        v[DIM] = 12.0;
        let a = json!({"index":0,"embedding":v});
        let b = json!({"index":1,"embedding":vec![1.0; 768]});
        let result = parse(&json!({"data":[b,a]}).to_string(), 2).unwrap();
        assert_eq!(result[0].len(), DIM);
        assert_eq!(&result[0][..2], &[0.6, 0.8]);
        for rows in [json!([a,a]), json!([a]), json!([a,{"index":1,"embedding":vec![0.0;768]}]),
            json!([a,{"index":1,"embedding":[1,2]}])] {
            assert!(parse(&json!({"data":rows}).to_string(), 2).is_err());
        }
    }
}
