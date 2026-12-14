//! Outil bash : la porte ouverte.
//!
//! Trois garde-fous, tous necessaires :
//!  1. timeout (sinon un `npm run dev` bloque le harness pour toujours) ;
//!  2. sortie tronquee (sinon un log de 40 Mo detruit le contexte) ;
//!  3. annulation (Ctrl+C tue l'enfant, il ne l'attend pas).
//!
//! ⚠️ Ce n'est pas un sandbox : l'outil execute reellement des commandes.
//! La restriction est du ressort de la couche permissions.

use super::types::{BashRecord, Tool, ToolContext, ToolResult, truncate};
use serde_json::{Value, json};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

/// `(programme, arguments)` : le shell par defaut, ou `HARNESS_SHELL`.
fn shell_command(command: &str) -> (String, Vec<String>) {
    let program = std::env::var("HARNESS_SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                std::env::var("COMSPEC").unwrap_or_else(|_| "cmd".to_string())
            } else {
                "/bin/sh".to_string()
            }
        });
    let flag = if cfg!(windows) && !program.to_ascii_lowercase().contains("sh") {
        "/C"
    } else {
        "-c"
    };
    (program, vec![flag.to_string(), command.to_string()])
}

pub fn run_shell(
    command: &str,
    cwd: &std::path::Path,
    timeout: Duration,
    abort: Option<&std::sync::atomic::AtomicBool>,
) -> ShellResult {
    let (program, args) = shell_command(command);
    let spawned = Command::new(&program)
        .args(&args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            return ShellResult {
                code: Some(1),
                stdout: String::new(),
                stderr: format!("lancement impossible ({program}): {e}"),
                timed_out: false,
            };
        }
    };

    // Les deux pipes sont pompes par des threads : attendre sans lire ferait
    // deadlock des que le tampon du systeme (64 Ko) est plein.
    let (tx, rx) = mpsc::channel();
    for (index, pipe) in [
        child.stdout.take().map(Pipe::Out),
        child.stderr.take().map(Pipe::Err),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = tx.clone();
        match pipe {
            Some(Pipe::Out(mut out)) => {
                std::thread::spawn(move || {
                    let mut buf = String::new();
                    let _ = out.read_to_string(&mut buf);
                    let _ = tx.send((index, buf));
                });
            }
            Some(Pipe::Err(mut err)) => {
                std::thread::spawn(move || {
                    let mut buf = String::new();
                    let _ = err.read_to_string(&mut buf);
                    let _ = tx.send((index, buf));
                });
            }
            None => {}
        }
    }
    drop(tx);

    let started = Instant::now();
    let mut timed_out = false;
    let mut status: Option<std::process::ExitStatus> = None;
    loop {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = Some(done);
                break;
            }
            Ok(None) => {}
            Err(_) => break,
        }
        if started.elapsed() > timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        if abort.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    let mut stdout = String::new();
    let mut stderr = String::new();
    // On borne l'attente des pompes : un enfant qui a laisse un petit-fils
    // vivant garderait le pipe ouvert sinon.
    let deadline = Instant::now() + Duration::from_millis(500);
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok((0, out)) => stdout = out,
            Ok((_, err)) => stderr = err,
            Err(_) => break,
        }
    }

    ShellResult {
        code: status.and_then(|s| s.code()),
        stdout,
        stderr,
        timed_out,
    }
}

enum Pipe {
    Out(std::process::ChildStdout),
    Err(std::process::ChildStderr),
}

pub struct Bash;

impl Tool for Bash {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Execute une commande shell dans le repertoire de travail et renvoie code de sortie, stdout et stderr. A privilegier pour tests, build et git."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": { "type": "string", "description": "Commande a executer" },
                "timeout_ms": { "type": "integer", "description": "Timeout en ms, defaut 60000, max 600000" }
            },
            "required": ["command"]
        })
    }

    fn read_only(&self) -> bool {
        false
    }

    fn run(&self, args: &Value, ctx: &ToolContext) -> ToolResult {
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if command.is_empty() {
            return ToolResult::err("command est vide");
        }
        let raw = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(60_000);
        let timeout = Duration::from_millis(raw.clamp(1000, 600_000));

        let started = Instant::now();
        let result = run_shell(&command, &ctx.cwd, timeout, ctx.abort);
        if let Some(hook) = ctx.on_bash {
            hook(BashRecord {
                cmd: command,
                code: result.code,
                ms: started.elapsed().as_millis(),
                out_bytes: result.stdout.len() + result.stderr.len(),
                timed_out: result.timed_out,
            });
        }

        let mut parts: Vec<String> = Vec::new();
        parts.push(if result.timed_out {
            format!("timeout apres {} ms", timeout.as_millis())
        } else {
            format!(
                "code de sortie: {}",
                result
                    .code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".into())
            )
        });
        if !result.stdout.trim().is_empty() {
            parts.push(format!("--- stdout ---\n{}", result.stdout.trim_end()));
        }
        if !result.stderr.trim().is_empty() {
            parts.push(format!("--- stderr ---\n{}", result.stderr.trim_end()));
        }
        if result.stdout.trim().is_empty() && result.stderr.trim().is_empty() {
            parts.push("(aucune sortie)".to_string());
        }
        let is_error = result.code != Some(0) || result.timed_out;
        ToolResult {
            content: truncate(&parts.join("\n"), ctx.max_output_chars),
            is_error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cwd() -> std::path::PathBuf {
        std::env::temp_dir()
    }

    fn shell_ok() -> bool {
        true
    }

    #[test]
    fn bash_renvoie_code_et_sorties() {
        if !shell_ok() {
            return;
        }
        let out = Bash.run(
            &json!({"command": "echo bonjour"}),
            &ToolContext::new(cwd(), 10_000),
        );
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("code de sortie: 0"), "{}", out.content);
        assert!(out.content.contains("bonjour"), "{}", out.content);
    }

    #[test]
    fn un_code_non_nul_est_une_erreur_d_outil() {
        let out = Bash.run(
            &json!({"command": "exit 3"}),
            &ToolContext::new(cwd(), 10_000),
        );
        assert!(out.is_error);
        assert!(out.content.contains("code de sortie: 3"), "{}", out.content);
    }

    #[test]
    fn la_sortie_est_tronquee_au_plafond() {
        let out = Bash.run(
            &json!({"command": "echo 0123456789"}),
            &ToolContext::new(cwd(), 20),
        );
        assert!(out.content.contains("caracteres omis"), "{}", out.content);
    }

    #[test]
    fn un_timeout_tue_l_enfant_et_le_dit() {
        let started = std::time::Instant::now();
        let out = run_shell(
            if cfg!(windows) {
                "ping -n 20 127.0.0.1 > nul"
            } else {
                "sleep 20"
            },
            &cwd(),
            Duration::from_millis(300),
            None,
        );
        assert!(out.timed_out, "{out:?}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "le process est tue, pas attendu"
        );
    }
}
