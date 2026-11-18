//! 可执行文件解析：PATH 扫描、npm 全局 shim 的 node 直连、.cmd 包装兜底。

use crate::config::{AgentConfig, CliKind, CommandSpec};
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ResolvedCommand {
    /// 真正启动的程序（例如 `pi.cmd`、`node.exe`）。
    pub program: PathBuf,
    /// program 之后、业务参数之前固定附加的参数（例如 node 的脚本路径）。
    pub prefix_args: Vec<String>,
    /// 是否必须经 `cmd /C` 启动（Windows 下 .cmd/.bat 且无法解析出 JS 入口时）。
    pub needs_cmd_shell: bool,
    /// 是否通过 npm 全局目录回退找到（doctor 会提示）。
    pub via_fallback: bool,
}

impl ResolvedCommand {
    pub fn display(&self) -> String {
        let mut parts = vec![self.program.display().to_string()];
        parts.extend(self.prefix_args.iter().cloned());
        parts.join(" ")
    }
}

/// 解析某个角色的启动命令。`cli` 决定默认程序名与 npm 全局回退目标，
/// 与角色（PM/开发）无关——任意角色都可以配置任意 CLI。
pub fn resolve(agent: &AgentConfig, cli: CliKind) -> Result<ResolvedCommand> {
    let spec = agent
        .command
        .clone()
        .unwrap_or_else(|| CommandSpec::Single(cli.default_program().to_string()));
    let parts = spec.parts();
    let Some(head) = parts.first().map(|s| s.trim().to_string()) else {
        bail!("{} 的启动命令为空", cli.label());
    };
    if head.is_empty() {
        bail!("{} 的启动命令为空", cli.label());
    }
    let prefix: Vec<String> = parts[1..].to_vec();

    // 1) 显式路径
    if looks_like_path(&head) {
        let path = PathBuf::from(&head);
        if !path.is_file() {
            bail!("{} 的启动命令不存在：{}", cli.label(), path.display());
        }
        return Ok(build_from_found(path, prefix, false));
    }

    // 2) PATH 查找
    if let Some(found) = find_in_path(&head) {
        return Ok(build_from_found(found, prefix, false));
    }

    // 3) npm 全局目录回退。只在用默认程序名时启用，避免用户自定义的命令
    //    因为找不到而被悄悄替换成 codebuddy/pi。
    if head.eq_ignore_ascii_case(cli.default_program()) {
        let (bin_names, packages) = cli.npm_fallback();
        if let Some(resolved) = npm_fallback(cli.default_program(), bin_names, packages, &prefix) {
            return Ok(resolved);
        }
    }

    bail!(
        "找不到可执行命令 `{head}`（{}）。请确认已安装并加入 PATH，或在配置文件里把 command 写成绝对路径 / 数组形式（如 [\"node\", \"C:/.../bin/codebuddy\"]）。",
        cli.label()
    )
}

fn looks_like_path(value: &str) -> bool {
    value.contains('/')
        || value.contains('\\')
        || value.ends_with(".cmd")
        || value.ends_with(".exe")
}

/// 找到了可执行文件：能解析出 JS 入口就用 node 直连，shim 指向原生 exe 就直接执行，
/// 否则返回原样（.cmd 交给 cmd /C）。
fn build_from_found(found: PathBuf, prefix: Vec<String>, via_fallback: bool) -> ResolvedCommand {
    let needs_shell = is_cmd_script(&found);
    if needs_shell {
        // opencode 这类包是预编译二进制：shim 里写的是 `...\bin\opencode.exe`，
        // 没有 JS 入口可给 node。直接执行那个 exe 比套一层 cmd /C 干净。
        if let Some(native) = shim_entry_from_shim(&found, &["exe"]) {
            return ResolvedCommand {
                program: native,
                prefix_args: prefix,
                needs_cmd_shell: false,
                via_fallback,
            };
        }
        if let (Some(script), Some(node)) = (js_entry_from_shim(&found), find_in_path("node")) {
            let mut prefix_args = vec![script.display().to_string()];
            prefix_args.extend(prefix);
            return ResolvedCommand {
                program: node,
                prefix_args,
                needs_cmd_shell: false,
                via_fallback,
            };
        }
    }
    ResolvedCommand {
        program: found,
        prefix_args: prefix,
        needs_cmd_shell: needs_shell,
        via_fallback,
    }
}

fn is_cmd_script(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("cmd") | Some("bat")
    )
}

/// 原生可执行文件（.exe/.com）：直接执行，不能当成 node 的脚本参数。
fn is_native_executable(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("exe") | Some("com")
    )
}

/// 从 npm 的 .cmd shim 里找出 node 要执行的 JS 入口。
fn js_entry_from_shim(shim: &Path) -> Option<PathBuf> {
    shim_entry_from_shim(shim, &["js", "mjs", "cjs"])
}

/// 在 npm shim 里找 node_modules 下指定扩展名的真实文件。
///
/// `%dp0%` / `%~dp0` 替换成 shim 所在目录（npm 的 shim 就是这么写相对路径的）。
fn shim_entry_from_shim(shim: &Path, extensions: &[&str]) -> Option<PathBuf> {
    let text = std::fs::read_to_string(shim).ok()?;
    let base = shim.parent()?;
    for token in text.split(['"', '\'', ' ', '\t', '\r', '\n', '(', ')']) {
        let token = token.trim();
        if !token.contains("node_modules") {
            continue;
        }
        let matches_ext = extensions.iter().any(|ext| {
            token
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", ext.to_ascii_lowercase()))
        });
        if !matches_ext {
            continue;
        }
        let replaced = token
            .replace("%dp0%", &base.display().to_string())
            .replace("%~dp0", &base.display().to_string())
            .replace("%dp0", &base.display().to_string());
        let candidate = PathBuf::from(replaced);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// npm 全局目录回退：`%APPDATA%\npm` 与 `%ProgramFiles%\nodejs`。
fn npm_fallback(
    primary_bin: &str,
    bin_names: &[&str],
    packages: &[&str],
    prefix: &[String],
) -> Option<ResolvedCommand> {
    let node = find_in_path("node")?;
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let npm = PathBuf::from(&appdata).join("npm");
        roots.push(npm.join("node_modules"));
        if let Some(found) = find_in_dir(&npm, primary_bin) {
            return Some(build_for_script_or_cmd(found, &node, prefix));
        }
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        roots.push(PathBuf::from(program_files).join("nodejs/node_modules"));
    }

    for root in roots {
        for package in packages {
            let package_dir = root.join(package);
            if !package_dir.is_dir() {
                continue;
            }
            for bin in bin_names {
                if let Some(script) = package_bin_script(&package_dir, bin) {
                    // 包里可能直接是个原生二进制（opencode 就是），不能再套 node。
                    if is_native_executable(&script) {
                        return Some(ResolvedCommand {
                            program: script,
                            prefix_args: prefix.to_vec(),
                            needs_cmd_shell: false,
                            via_fallback: true,
                        });
                    }
                    let mut prefix_args = vec![script.display().to_string()];
                    prefix_args.extend(prefix.iter().cloned());
                    return Some(ResolvedCommand {
                        program: node.clone(),
                        prefix_args,
                        needs_cmd_shell: false,
                        via_fallback: true,
                    });
                }
            }
        }
        // 直接找包目录下的 bin 文件（没有 package.json bin 字段时）
        for package in packages {
            let package_dir = root.join(package);
            for bin in bin_names {
                for ext in executable_extensions() {
                    let candidate = package_dir.join("bin").join(format!("{bin}{ext}"));
                    if !candidate.is_file() {
                        continue;
                    }
                    if is_native_executable(&candidate) {
                        return Some(ResolvedCommand {
                            program: candidate,
                            prefix_args: prefix.to_vec(),
                            needs_cmd_shell: false,
                            via_fallback: true,
                        });
                    }
                    let mut prefix_args = vec![candidate.display().to_string()];
                    prefix_args.extend(prefix.iter().cloned());
                    return Some(ResolvedCommand {
                        program: node.clone(),
                        prefix_args,
                        needs_cmd_shell: false,
                        via_fallback: true,
                    });
                }
            }
        }
    }
    None
}

fn build_for_script_or_cmd(found: PathBuf, node: &Path, prefix: &[String]) -> ResolvedCommand {
    if is_cmd_script(&found) {
        if let Some(script) = js_entry_from_shim(&found) {
            let mut prefix_args = vec![script.display().to_string()];
            prefix_args.extend(prefix.iter().cloned());
            return ResolvedCommand {
                program: node.to_path_buf(),
                prefix_args,
                needs_cmd_shell: false,
                via_fallback: true,
            };
        }
        return ResolvedCommand {
            program: found,
            prefix_args: prefix.to_vec(),
            needs_cmd_shell: true,
            via_fallback: true,
        };
    }
    ResolvedCommand {
        program: found,
        prefix_args: prefix.to_vec(),
        needs_cmd_shell: false,
        via_fallback: true,
    }
}

fn package_bin_script(package_dir: &Path, bin_name: &str) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(package_dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let bin = value.get("bin")?;
    let relative = match bin {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Object(map) => map.get(bin_name)?.as_str()?.to_string(),
        _ => return None,
    };
    let path = package_dir.join(relative);
    if path.is_file() { Some(path) } else { None }
}

fn find_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        let candidate = dir.join(name);
        return if candidate.is_file() {
            Some(candidate)
        } else {
            None
        };
    }
    // Windows 上优先带扩展名的可执行文件：npm 目录里常见同名的无扩展名 shell 脚本，
    // 直接执行会得到 "不是有效的 Win32 应用程序"。
    for ext in executable_extensions() {
        let candidate = dir.join(format!("{name}{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn executable_extensions() -> Vec<&'static str> {
    if cfg!(windows) {
        vec![".exe", ".cmd", ".bat", ".com"]
    } else {
        vec![""]
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if !cfg!(windows) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            continue;
        }
        // 如果调用方已经写死了扩展名，直接检查。
        if Path::new(name).extension().is_some() {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            continue;
        }
        for ext in executable_extensions() {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Windows 下用 `cmd /C` 包一层，其余平台直接执行。
pub fn build_command(resolved: &ResolvedCommand, args: &[String]) -> tokio::process::Command {
    #[cfg(windows)]
    if resolved.needs_cmd_shell {
        let mut line = quote_windows(&resolved.program.display().to_string());
        for arg in resolved.prefix_args.iter().chain(args.iter()) {
            line.push(' ');
            line.push_str(&quote_windows(arg));
        }
        let mut cmd = tokio::process::Command::new("cmd.exe");
        cmd.arg("/C").arg(line);
        hide_console_window(&mut cmd);
        return cmd;
    }

    let mut cmd = tokio::process::Command::new(&resolved.program);
    cmd.args(&resolved.prefix_args).args(args);
    hide_console_window(&mut cmd);
    cmd
}

/// 后端自身以隐藏窗口方式启动时，子进程仍可能弹出新的控制台窗口。
/// `CREATE_NO_WINDOW` 让 node/cmd 子进程完全无窗口运行，不影响 stdin/stdout 管道。
#[cfg(windows)]
fn hide_console_window(cmd: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console_window(_cmd: &mut tokio::process::Command) {}

#[cfg(windows)]
fn quote_windows(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value.chars().any(|c| {
            c.is_whitespace() || matches!(c, '"' | '&' | '|' | '<' | '>' | '^' | '(' | ')')
        });
    if needs_quotes {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// 启动前的一行说明，便于日志追溯。
pub fn describe(resolved: &ResolvedCommand, args: &[String]) -> String {
    let mut parts = vec![resolved.display()];
    parts.extend(args.iter().cloned());
    parts.join(" ")
}

/// 供 doctor 使用：执行一次 `--version` 验证命令真的能起来。
pub async fn probe_version(resolved: &ResolvedCommand, extra: &[String]) -> Result<String> {
    let mut args = vec!["--version".to_string()];
    args.extend_from_slice(extra);
    let mut cmd = build_command(resolved, &args);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let output = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output())
        .await
        .context("执行 --version 超时（30 秒）")?
        .with_context(|| format!("启动命令失败：{}", resolved.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let summary = if !stdout.is_empty() { stdout } else { stderr };
    if !output.status.success() {
        bail!(
            "退出码 {:?}：{}",
            output.status.code(),
            crate::protocol::one_line(&summary, 200)
        );
    }
    Ok(crate::protocol::one_line(&summary, 120))
}
