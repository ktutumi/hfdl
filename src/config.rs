use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub base_dirs: Vec<String>,
    pub default_base_dir: String,
    /// Legacy singular key (pre multi-base-dir configs). Read for backward
    /// compatibility and migrated into `base_dirs` on load; never written.
    #[serde(default, skip_serializing)]
    pub base_dir: Option<String>,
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
            base_dirs: vec!["~/models".to_string()],
            default_base_dir: "~/models".to_string(),
            base_dir: None,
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
        // Inspect the raw table first so a legacy singular `base_dir` can be
        // told apart from the new `base_dirs` / `default_base_dir` keys.
        let table: toml::Table = toml::from_str(&text)
            .map_err(|e| format!("設定ファイルの解析に失敗しました ({}): {e}", path.display()))?;
        let has_base_dirs = table.contains_key("base_dirs");
        let mut cfg: Config = toml::from_str(&text)
            .map_err(|e| format!("設定ファイルの解析に失敗しました ({}): {e}", path.display()))?;
        if let Some(legacy) = cfg.base_dir.take() {
            let legacy = legacy.trim().to_string();
            if !legacy.is_empty() {
                if has_base_dirs {
                    // Both forms present: keep the new list, fold the legacy
                    // entry in so nothing is silently lost.
                    if !cfg.base_dirs.contains(&legacy) {
                        cfg.base_dirs.push(legacy);
                    }
                } else {
                    // Legacy-only config: the singular dir becomes the sole
                    // registered entry and the default.
                    cfg.default_base_dir = legacy.clone();
                    cfg.base_dirs = vec![legacy];
                }
            }
        }
        cfg.normalize_base_dirs();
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
        // Always write the new format (the legacy key is skip_serializing).
        let mut cfg = self.clone();
        cfg.base_dir = None;
        cfg.normalize_base_dirs();
        let text = toml::to_string_pretty(&cfg).map_err(|e| format!("設定の直列化に失敗: {e}"))?;
        std::fs::write(path, text).map_err(|e| format!("設定を保存できません: {e}"))
    }

    /// Trim entries, drop empties/duplicates, and guarantee a non-empty list
    /// whose first entry is the fallback default.
    pub fn normalize_base_dirs(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        for dir in &self.base_dirs {
            let dir = dir.trim().to_string();
            if !dir.is_empty() && !seen.contains(&dir) {
                seen.push(dir);
            }
        }
        if seen.is_empty() {
            seen.push("~/models".to_string());
        }
        self.base_dirs = seen;
        self.default_base_dir = self.default_base_dir.trim().to_string();
        if !self.base_dirs.contains(&self.default_base_dir) {
            self.default_base_dir = self.base_dirs[0].clone();
        }
    }

    pub fn add_base_dir(&mut self, dir: &str) -> Result<(), String> {
        let dir = dir.trim();
        if dir.is_empty() {
            return Err("ベースディレクトリを入力してください".to_string());
        }
        if self.base_dirs.iter().any(|d| d == dir) {
            return Err(format!("既に登録されています: {dir}"));
        }
        self.base_dirs.push(dir.to_string());
        Ok(())
    }

    /// Remove the entry at `index`, returning it. The last remaining entry
    /// cannot be removed; removing the default promotes the first entry.
    pub fn remove_base_dir(&mut self, index: usize) -> Result<String, String> {
        if self.base_dirs.len() <= 1 {
            return Err("最後の1件は削除できません".to_string());
        }
        if index >= self.base_dirs.len() {
            return Err("削除対象がありません".to_string());
        }
        let removed = self.base_dirs.remove(index);
        if self.default_base_dir == removed {
            self.default_base_dir = self.base_dirs[0].clone();
        }
        Ok(removed)
    }

    pub fn set_default_base_dir(&mut self, index: usize) {
        if let Some(dir) = self.base_dirs.get(index) {
            self.default_base_dir = dir.clone();
        }
    }

    pub fn default_base_dir_index(&self) -> usize {
        self.base_dirs
            .iter()
            .position(|d| d == &self.default_base_dir)
            .unwrap_or(0)
    }
}

pub fn base_path_for(dir: &str) -> PathBuf {
    expand_tilde(dir)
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
        assert_eq!(missing.base_dirs, vec!["~/models".to_string()]);
        assert_eq!(missing.default_base_dir, "~/models");
        // Legacy singular base_dir loads as sole entry + default, and
        // saving migrates to the new format only.
        std::fs::write(&path, "base_dir = \"/data/models\"\n").unwrap();
        let partial = Config::load_from(&path).unwrap();
        assert_eq!(partial.base_dirs, vec!["/data/models".to_string()]);
        assert_eq!(partial.default_base_dir, "/data/models");
        assert_eq!(partial.memory.limit_mb, 512);
        partial.save_to(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("base_dirs = [\"/data/models\"]"), "{saved}");
        assert!(
            saved.contains("default_base_dir = \"/data/models\""),
            "{saved}"
        );
        assert!(!saved.contains("\nbase_dir ="), "{saved}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base_dirs_new_format_and_fallbacks() {
        let dir = std::env::temp_dir().join(format!("hfdl-test-bd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // New format loads as-is.
        std::fs::write(
            &path,
            "base_dirs = [\"~/models\", \"/data/models\"]\ndefault_base_dir = \"/data/models\"\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.base_dirs.len(), 2);
        assert_eq!(cfg.default_base_dir, "/data/models");
        assert_eq!(cfg.default_base_dir_index(), 1);
        // Empty list -> default ~/models.
        std::fs::write(&path, "base_dirs = []\n").unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.base_dirs, vec!["~/models".to_string()]);
        assert_eq!(cfg.default_base_dir, "~/models");
        // Default not in list -> first entry.
        std::fs::write(
            &path,
            "base_dirs = [\"/a\", \"/b\"]\ndefault_base_dir = \"/missing\"\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.default_base_dir, "/a");
        // Duplicates and blanks are normalized away.
        std::fs::write(&path, "base_dirs = [\"/a\", \" /a \", \"\", \"/b\"]\n").unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.base_dirs, vec!["/a".to_string(), "/b".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base_dir_add_remove_rules() {
        let mut cfg = Config::default();
        // Duplicate prevention (including after trimming).
        assert!(cfg.add_base_dir("~/models").is_err());
        assert!(cfg.add_base_dir("  ~/models  ").is_err());
        assert!(cfg.add_base_dir("").is_err());
        cfg.add_base_dir("/data/models").unwrap();
        cfg.add_base_dir("/Volumes/SSD/models").unwrap();
        assert_eq!(cfg.base_dirs.len(), 3);
        // Deleting the default promotes the first remaining entry.
        cfg.set_default_base_dir(1);
        assert_eq!(cfg.default_base_dir, "/data/models");
        let removed = cfg.remove_base_dir(1).unwrap();
        assert_eq!(removed, "/data/models");
        assert_eq!(cfg.default_base_dir, "~/models");
        // Deleting a non-default keeps the default.
        cfg.remove_base_dir(1).unwrap();
        assert_eq!(cfg.base_dirs, vec!["~/models".to_string()]);
        assert_eq!(cfg.default_base_dir, "~/models");
        // Last remaining entry cannot be deleted.
        assert!(cfg.remove_base_dir(0).is_err());
        assert_eq!(cfg.base_dirs.len(), 1);
    }
}
