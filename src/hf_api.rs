//! Hugging Face API access. The revision is a parameter throughout;
//! the v0.1 UI always passes "main".

use crate::classify::RepoFile;
use serde::Deserialize;

pub const DEFAULT_ENDPOINT: &str = "https://huggingface.co";

pub fn endpoint() -> String {
    std::env::var("HF_ENDPOINT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_ENDPOINT.to_string())
}

/// Token from HF_TOKEN, else ~/.cache/huggingface/token. Never stored.
pub fn load_token() -> Option<String> {
    if let Ok(t) = std::env::var("HF_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Some(t);
        }
    }
    let path = crate::config::home_dir()
        .join(".cache")
        .join("huggingface")
        .join("token");
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn make_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("hfdl/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTPクライアントを作成できません: {e}"))
}

fn percent_encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn download_url(repo: &str, revision: &str, path: &str) -> String {
    let encoded_path = path
        .split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    format!(
        "{}/{}/resolve/{}/{}",
        endpoint(),
        repo,
        percent_encode_segment(revision),
        encoded_path
    )
}

#[derive(Debug, Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    entry_type: String,
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    lfs: Option<LfsInfo>,
}

#[derive(Debug, Deserialize)]
struct LfsInfo {
    oid: String,
    #[serde(default)]
    size: u64,
}

/// Fetch the recursive file tree with LFS size / SHA-256 info.
pub async fn fetch_tree(
    client: &reqwest::Client,
    repo: &str,
    revision: &str,
    token: Option<&str>,
) -> Result<Vec<RepoFile>, String> {
    let url = format!(
        "{}/api/models/{}/tree/{}?recursive=true",
        endpoint(),
        repo,
        percent_encode_segment(revision)
    );
    let mut req = client.get(&url);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.map_err(|e| {
        let mut msg = format!("HF APIへの接続に失敗しました: {e}");
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            msg.push_str(&format!(": {s}"));
            source = s.source();
        }
        msg
    })?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let hint = match status.as_u16() {
            401 | 403 => " (gated repo の可能性があります。HF_TOKEN を確認してください)",
            404 => " (リポジトリが見つかりません。account/model を確認してください)",
            _ => "",
        };
        let detail: String = body.chars().take(200).collect();
        return Err(format!("HF APIエラー {status}{hint}: {detail}"));
    }
    let entries: Vec<TreeEntry> = resp
        .json()
        .await
        .map_err(|e| format!("HF APIレスポンスの解析に失敗しました: {e}"))?;
    Ok(entries
        .into_iter()
        .filter(|e| e.entry_type == "file")
        .map(|e| {
            let (size, sha256) = match &e.lfs {
                Some(lfs) => (
                    if lfs.size > 0 { lfs.size } else { e.size },
                    Some(lfs.oid.clone()),
                ),
                None => (e.size, None),
            };
            RepoFile {
                path: e.path,
                size,
                sha256,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encoding() {
        let u = download_url("unsloth/Qwen3-8B-GGUF", "main", "sub dir/model Q4.gguf");
        assert!(
            u.ends_with("/unsloth/Qwen3-8B-GGUF/resolve/main/sub%20dir/model%20Q4.gguf"),
            "{u}"
        );
    }

    /// Smoke check against a real public repo (tree listing only,
    /// no model download). Run with: cargo test -- --ignored
    #[tokio::test]
    #[ignore]
    async fn smoke_fetch_tree_public_repo() {
        let client = make_client().unwrap();
        let files = fetch_tree(&client, "openai-community/gpt2", "main", None)
            .await
            .expect("tree fetch should succeed");
        assert!(files.iter().any(|f| f.path == "config.json"), "{files:?}");
        assert!(files.iter().all(|f| f.size > 0 || f.path.ends_with(".md")));
    }
}
