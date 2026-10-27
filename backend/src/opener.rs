//! 用外部程序打开项目目录：文件管理器 / VS Code / 终端。
//!
//! 只接受固定的几种目标，不接受任意命令，避免变成远程执行入口。

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTarget {
    /// 系统文件管理器（资源管理器 / Finder）
    Explorer,
    /// VS Code（依赖 `code` 命令在 PATH 里）
    Code,
    /// 系统终端，工作目录就是项目目录
    Terminal,
}

impl OpenTarget {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "explorer" | "files" | "folder" | "" => Some(Self::Explorer),
            "vscode" | "code" => Some(Self::Code),
            "terminal" | "shell" => Some(Self::Terminal),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Explorer => "文件管理器",
            Self::Code => "VS Code",
            Self::Terminal => "终端",
        }
    }
}

/// 用指定程序打开目录；进程后台拉起，不等它退出。
pub fn open_path(dir: &Path, target: OpenTarget) -> Result<()> {
    if !dir.is_dir() {
        bail!("目录不存在：{}", dir.display());
    }
    platform_open(dir, target)
}

/// 注册表里存的是正斜杠路径（`D:/project/x`），explorer / cmd 只认反斜杠，
/// 传正斜杠时资源管理器会静默回落到「文档」目录。
#[cfg(windows)]
fn windows_path(dir: &Path) -> std::path::PathBuf {
    let text = dir.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
    std::path::PathBuf::from(text.replace('/', r"\"))
}

/// 以后台方式拉起 GUI 程序：不弹控制台黑窗口。
#[cfg(windows)]
fn spawn_hidden(command: &mut Command) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW).spawn()
}

/// 直接找 VS Code 的 Code.exe：比 `cmd /C code` 干净，不会闪黑窗口。
#[cfg(windows)]
fn vscode_exe() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("Programs/Microsoft VS Code/Code.exe"));
    }
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = std::env::var(key) {
            candidates.push(PathBuf::from(base).join("Microsoft VS Code/Code.exe"));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

#[cfg(windows)]
fn platform_open(dir: &Path, target: OpenTarget) -> Result<()> {
    let dir = windows_path(dir);
    let dir = dir.as_path();
    match target {
        OpenTarget::Explorer => {
            let mut command = Command::new("explorer");
            command.arg(dir);
            spawn_hidden(&mut command).context("启动资源管理器失败")?;
            Ok(())
        }
        OpenTarget::Terminal => {
            // 终端需要可见窗口，不能用 CREATE_NO_WINDOW；`start` 会新开一个控制台。
            Command::new("cmd")
                .args(["/C", "start", "", "cmd", "/K", "cd", "/d"])
                .arg(dir)
                .spawn()
                .context("启动终端失败")?;
            Ok(())
        }
        OpenTarget::Code => {
            if let Some(exe) = vscode_exe() {
                let mut command = Command::new(exe);
                command.arg(dir);
                spawn_hidden(&mut command).context("启动 VS Code 失败")?;
                return Ok(());
            }
            // 兜底：PATH 里的 code.cmd，只能经 cmd 启动，仍隐藏控制台。
            if !command_exists("code") {
                bail!("没有找到 VS Code：既没有 Code.exe，也没有 PATH 里的 code 命令");
            }
            let mut command = Command::new("cmd");
            command.args(["/C", "start", "", "code"]).arg(dir);
            spawn_hidden(&mut command).context("启动 VS Code 失败")?;
            Ok(())
        }
    }
}

#[cfg(windows)]
fn command_exists(name: &str) -> bool {
    Command::new("where")
        .arg(name)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn platform_open(dir: &Path, target: OpenTarget) -> Result<()> {
    let mut command = Command::new("open");
    match target {
        OpenTarget::Explorer => {
            command.arg(dir);
        }
        OpenTarget::Code => {
            command.args(["-a", "Visual Studio Code"]).arg(dir);
        }
        OpenTarget::Terminal => {
            command.args(["-a", "Terminal"]).arg(dir);
        }
    }
    command.spawn().context("启动外部程序失败")?;
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_open(dir: &Path, target: OpenTarget) -> Result<()> {
    match target {
        OpenTarget::Explorer => {
            Command::new("xdg-open")
                .arg(dir)
                .spawn()
                .context("启动文件管理器失败")?;
        }
        OpenTarget::Code => {
            Command::new("code")
                .arg(dir)
                .spawn()
                .context("没有找到 VS Code 的 code 命令")?;
        }
        OpenTarget::Terminal => {
            Command::new("x-terminal-emulator")
                .arg(dir)
                .spawn()
                .context("启动终端失败")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_targets_and_rejects_others() {
        assert_eq!(OpenTarget::parse("explorer"), Some(OpenTarget::Explorer));
        assert_eq!(OpenTarget::parse(""), Some(OpenTarget::Explorer));
        assert_eq!(OpenTarget::parse("VSCODE"), Some(OpenTarget::Code));
        assert_eq!(OpenTarget::parse("code"), Some(OpenTarget::Code));
        assert_eq!(OpenTarget::parse("terminal"), Some(OpenTarget::Terminal));
        assert_eq!(OpenTarget::parse("rm -rf /"), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_uses_backslashes() {
        let converted = windows_path(Path::new("D:/project/my app/code"));
        assert_eq!(converted.to_string_lossy(), r"D:\project\my app\code");
    }

    #[test]
    fn rejects_missing_directory() {
        let missing = std::env::temp_dir().join("ai-team-opener-missing-dir");
        let _ = std::fs::remove_dir_all(&missing);
        assert!(open_path(&missing, OpenTarget::Explorer).is_err());
    }
}
