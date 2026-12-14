//! L'environnement de la machine, mesure une fois.
//!
//! Le bug qui coute le plus de tours n'est pas dans le harness : le modele ecrit
//! `ls` sur Windows, l'outil repond " 'ls' n'est pas reconnu ", et il improvise.
//! Ce n'est pas un probleme de modele, c'est un probleme d'information : on dit
//! donc au modele ce qui existe reellement, sans jamais affirmer un faux negatif.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsKind {
    Windows,
    Mac,
    Linux,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellFamily {
    Cmd,
    PowerShell,
    Posix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub os: String,
    pub os_kind: OsKind,
    pub arch: String,
    /// Shell que l'outil bash utilise reellement.
    pub shell: String,
    pub family: ShellFamily,
    pub cwd: PathBuf,
}

pub fn detect(cwd: &Path) -> Platform {
    let os_kind = if cfg!(windows) {
        OsKind::Windows
    } else if cfg!(target_os = "macos") {
        OsKind::Mac
    } else if cfg!(target_os = "linux") {
        OsKind::Linux
    } else {
        OsKind::Other
    };
    let shell = std::env::var("HARNESS_SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if matches!(os_kind, OsKind::Windows) {
                std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string())
            } else {
                std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
            }
        });
    Platform {
        os: std::env::consts::OS.to_string(),
        os_kind,
        arch: std::env::consts::ARCH.to_string(),
        family: shell_family(&shell),
        shell,
        cwd: cwd.to_path_buf(),
    }
}

fn shell_family(shell: &str) -> ShellFamily {
    let lower = shell.to_ascii_lowercase();
    if lower.contains("cmd") {
        ShellFamily::Cmd
    } else if lower.contains("powershell") || lower.contains("pwsh") {
        ShellFamily::PowerShell
    } else {
        ShellFamily::Posix
    }
}

impl Platform {
    /// Ligne unique pour le prompt systeme : ce que le modele doit savoir et
    /// qu'il ne peut pas deviner (shell, OS, cwd).
    pub fn summary(&self) -> String {
        format!(
            "os: {} ({}) | arch: {} | shell: {} | cwd: {}",
            self.os,
            self.family_name(),
            self.arch,
            self.shell,
            self.cwd.display()
        )
    }

    pub fn family_name(&self) -> &'static str {
        match self.family {
            ShellFamily::Cmd => "cmd",
            ShellFamily::PowerShell => "powershell",
            ShellFamily::Posix => "posix",
        }
    }

    /// Sonde une commande sans supposer qu'elle existe : `where` sous Windows,
    /// `command -v` ailleurs. Une sonde qui echoue ne prouve pas l'absence, donc
    /// on ne l'utilise que pour AJOUTER une information positive.
    pub fn has_command(&self, name: &str) -> bool {
        let mut command = match self.family {
            ShellFamily::Cmd => {
                let mut c = Command::new("cmd");
                c.args(["/C", &format!("where {name} >nul 2>nul")]);
                c
            }
            _ => {
                let mut c = Command::new(&self.shell);
                c.args(["-c", &format!("command -v {name} >/dev/null 2>&1")]);
                c
            }
        };
        command
            .current_dir(&self.cwd)
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecte_l_os_le_shell_et_le_dossier() {
        let platform = detect(Path::new("."));
        assert!(!platform.shell.is_empty());
        assert!(platform.summary().contains("cwd:"));
        assert_eq!(platform.os, std::env::consts::OS);
    }

    #[test]
    fn la_famille_de_shell_est_reconnue() {
        assert_eq!(
            shell_family("C:\\Windows\\system32\\cmd.exe"),
            ShellFamily::Cmd
        );
        assert_eq!(
            shell_family("C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
            ShellFamily::PowerShell
        );
        assert_eq!(shell_family("/bin/bash"), ShellFamily::Posix);
        assert_eq!(shell_family("/usr/bin/zsh"), ShellFamily::Posix);
    }
}
