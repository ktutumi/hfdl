use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub base_dir: String,
    pub patterns: Vec<String>,
    pub default_pattern: String,
    pub memory: MemoryConfig,
    pub verify_hash: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    pub limit_enabled: bool,
    pub limit_mb: u64,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            limit_enabled: true,
            limit_mb: 512,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_dir: "~/models".to_string(),
            patterns: vec![
                "{account}/{model}".to_string(),
                "{account}--{model}".to_string(),
                "{account}/{model}/{quant}".to_string(),
            ],
            default_pattern: "{account}/{model}".to_string(),
            memory: MemoryConfig::default(),
            verify_hash: true,
        }
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        home_dir().join(".config").join("hfdl").join("config.toml")
    }

    /// Load config; missing file yields defaults. Parse errors are reported
    /// so the user can fix the TOML instead of silently losing settings.
    pub fn load_from(path: &Path) -> Result<Config, String> {
        if !path.exists() {
            return Ok(Config::default());
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("設定ファイルを読めません ({}): {e}", path.display()))?;
        let mut cfg: Config = toml::from_str(&text)
            .map_err(|e| format!("設定ファイルの解析に失敗しました ({}): {e}", path.display()))?;
        if cfg.patterns.is_empty() {
            cfg.patterns = Config::default().patterns;
        }
        if !cfg.patterns.contains(&cfg.default_pattern) {
            cfg.default_pattern = cfg.patterns[0].clone();
        }
        Ok(cfg)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("設定ディレクトリを作成できません: {e}"))?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| format!("設定の直列化に失敗: {e}"))?;
        std::fs::write(path, text).map_err(|e| format!("設定を保存できません: {e}"))
    }

    pub fn base_path(&self) -> PathBuf {
        expand_tilde(&self.base_dir)
    }
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    #[cfg(windows)]
    if let Ok(h) = std::env::var("USERPROFILE") {
        return PathBuf::from(h);
    }
    PathBuf::from(".")
}

pub fn expand_tilde(s: &str) -> PathBuf {
    if s == "~" {
        return home_dir();
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(s)
}

/// Simultaneous connections derived from the soft memory budget.
/// Approx. 4 MiB of buffers per connection (spec v1).
pub fn connections_for(limit_enabled: bool, limit_mb: u64) -> usize {
    if !limit_enabled {
        return 32;
    }
    ((limit_mb / 4) as usize).clamp(1, 32)
}

/// Predicted effective parallelism shown on the settings screen:
/// (parallel files, chunks per file, total connections).
pub fn predicted_parallelism(limit_enabled: bool, limit_mb: u64) -> (usize, usize, usize) {
    let conn = connections_for(limit_enabled, limit_mb);
    let files = (conn / 4).clamp(1, 4);
    let chunks = (conn / files).max(1);
    (files, chunks, conn)
}

/// Parse `account/model`, a Hugging Face URL, or a resolve/tree URL
/// into (account, model).
pub fn parse_repo_input(input: &str) -> Result<(String, String), String> {
    let s = input.trim().trim_end_matches('/');
    if s.is_empty() {
        return Err("リポジトリを入力してください (例: unsloth/Qwen3-8B-GGUF)".to_string());
    }
    let path = if let Some(rest) = s
        .strip_prefix("https://huggingface.co/")
        .or_else(|| s.strip_prefix("http://huggingface.co/"))
        .or_else(|| s.strip_prefix("huggingface.co/"))
        .or_else(|| s.strip_prefix("hf.co/"))
    {
        rest
    } else if s.contains("://") {
        return Err("huggingface.co のURLか account/model 形式で入力してください".to_string());
    } else {
        s
    };
    // Strip query/fragment and trailing /tree/... /resolve/... /blob/... parts.
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // datasets/ and spaces/ prefixes are not model repos.
    if matches!(parts.first(), Some(&"datasets") | Some(&"spaces")) {
        return Err("モデルリポジトリを指定してください (datasets/spaces は対象外)".to_string());
    }
    if parts.len() > 2 {
        // account/model/tree/main etc. -> keep first two segments.
        if matches!(
            parts[2],
            "tree" | "resolve" | "blob" | "discussions" | "commits"
        ) {
            parts.truncate(2);
        } else {
            return Err(format!("account/model 形式ではありません: {input}"));
        }
    }
    if parts.len() != 2 {
        return Err(format!("account/model 形式ではありません: {input}"));
    }
    let valid = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid(parts[0]) || !valid(parts[1]) {
        return Err(format!(
            "リポジトリ名に使えない文字が含まれています: {input}"
        ));
    }
    Ok((parts[0].to_string(), parts[1].to_string()))
}

fn sanitize_component(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect()
}

/// Resolve a directory pattern into a relative path.
/// Variables: {account} {model} {repo} {quant} {revision}.
/// A missing quant resolves to an empty component (collapsed).
pub fn resolve_pattern(
    pattern: &str,
    account: &str,
    model: &str,
    quant: Option<&str>,
    revision: &str,
) -> PathBuf {
    let repo = format!("{account}--{model}");
    let replaced = pattern
        .replace("{account}", &sanitize_component(account))
        .replace("{model}", &sanitize_component(model))
        .replace("{repo}", &sanitize_component(&repo))
        .replace("{quant}", &sanitize_component(quant.unwrap_or("")))
        .replace("{revision}", &sanitize_component(revision));
    let mut out = PathBuf::new();
    for comp in replaced.split(['/', '\\']) {
        let comp = comp.trim_matches('-');
        if !comp.is_empty() && comp != "." && comp != ".." {
            out.push(comp);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_plain_and_url() {
        assert_eq!(
            parse_repo_input("unsloth/Qwen3-8B-GGUF").unwrap(),
            ("unsloth".into(), "Qwen3-8B-GGUF".into())
        );
        assert_eq!(
            parse_repo_input("https://huggingface.co/unsloth/Qwen3-8B-GGUF").unwrap(),
            ("unsloth".into(), "Qwen3-8B-GGUF".into())
        );
        assert_eq!(
            parse_repo_input("https://huggingface.co/Qwen/Qwen3-8B/tree/main").unwrap(),
            ("Qwen".into(), "Qwen3-8B".into())
        );
        assert!(parse_repo_input("").is_err());
        assert!(parse_repo_input("justone").is_err());
        assert!(parse_repo_input("a/b/c").is_err());
        assert!(parse_repo_input("https://example.com/a/b").is_err());
    }

    #[test]
    fn pattern_resolution() {
        assert_eq!(
            resolve_pattern(
                "{account}/{model}",
                "unsloth",
                "Qwen3-8B-GGUF",
                None,
                "main"
            ),
            PathBuf::from("unsloth/Qwen3-8B-GGUF")
        );
        assert_eq!(
            resolve_pattern(
                "{account}--{model}",
                "unsloth",
                "Qwen3-8B-GGUF",
                None,
                "main"
            ),
            PathBuf::from("unsloth--Qwen3-8B-GGUF")
        );
        assert_eq!(
            resolve_pattern(
                "{account}/{model}/{quant}",
                "a",
                "m",
                Some("Q4_K_M"),
                "main"
            ),
            PathBuf::from("a/m/Q4_K_M")
        );
        // Missing quant collapses cleanly.
        assert_eq!(
            resolve_pattern("{account}/{model}/{quant}", "a", "m", None, "main"),
            PathBuf::from("a/m")
        );
        assert_eq!(
            resolve_pattern("{repo}@{revision}", "a", "m", None, "main"),
            PathBuf::from("a--m@main")
        );
    }

    #[test]
    fn memory_budget() {
        assert_eq!(connections_for(true, 512), 32);
        assert_eq!(connections_for(true, 64), 16);
        assert_eq!(connections_for(true, 8), 2);
        assert_eq!(connections_for(true, 1), 1);
        assert_eq!(connections_for(true, 0), 1);
        assert_eq!(connections_for(false, 1), 32);
        assert_eq!(predicted_parallelism(true, 512), (4, 8, 32));
        assert_eq!(predicted_parallelism(true, 64), (4, 4, 16));
        assert_eq!(predicted_parallelism(true, 16), (1, 4, 4));
    }

    #[test]
    fn config_defaults_and_roundtrip() {
        let cfg = Config::default();
        assert_eq!(cfg.memory.limit_mb, 512);
        assert!(cfg.memory.limit_enabled);
        assert!(cfg.verify_hash);
        let dir = std::env::temp_dir().join(format!("hfdl-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        cfg.save_to(&path).unwrap();
        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded.patterns, cfg.patterns);
        assert_eq!(loaded.default_pattern, cfg.default_pattern);
        // Missing file -> defaults.
        let missing = Config::load_from(&dir.join("nope.toml")).unwrap();
        assert_eq!(missing.base_dir, "~/models");
        // Partial TOML fills defaults.
        std::fs::write(&path, "base_dir = \"/data/models\"\n").unwrap();
        let partial = Config::load_from(&path).unwrap();
        assert_eq!(partial.base_dir, "/data/models");
        assert_eq!(partial.memory.limit_mb, 512);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
