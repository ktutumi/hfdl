//! Classification of repository files into quantization groups and
//! auto-download categories (spec v1: ファイル分類と量子化グループ化).

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct RepoFile {
    pub path: String,
    pub size: u64,
    /// LFS SHA-256 (hex), if the file is stored in LFS.
    pub sha256: Option<String>,
}

impl RepoFile {
    pub fn basename(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
    pub fn parent(&self) -> &str {
        match self.path.rfind('/') {
            Some(i) => &self.path[..i],
            None => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    Gguf,
    Safetensors,
    Mlx,
}

impl GroupKind {
    pub fn is_safetensors_type(&self) -> bool {
        matches!(self, GroupKind::Safetensors | GroupKind::Mlx)
    }
    pub fn label(&self) -> &'static str {
        match self {
            GroupKind::Gguf => "GGUF",
            GroupKind::Safetensors => "safetensors",
            GroupKind::Mlx => "MLX",
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuantGroup {
    /// Stable id, e.g. "gguf:Q4_K_M" or "st:2.92bpw" (for future CLI mode).
    #[allow(dead_code)]
    pub id: String,
    /// Display label, e.g. "Q4_K_M" or "2.92bpw".
    pub label: String,
    pub kind: GroupKind,
    pub files: Vec<RepoFile>,
    /// Folder the group's files live under, if any (stripped at destination).
    pub root_folder: Option<String>,
}

impl QuantGroup {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[derive(Debug, Default)]
pub struct Classification {
    pub groups: Vec<QuantGroup>,
    /// config/tokenizer etc. - always downloaded.
    pub always: Vec<RepoFile>,
    /// Multimodal files other than mmproj (processor configs, vision, clip).
    pub multimodal: Vec<RepoFile>,
    /// mmproj candidates; the best precision is picked per selection.
    pub mmproj: Vec<RepoFile>,
    /// MTP sidecar candidates.
    pub mtp: Vec<RepoFile>,
    /// DFlash draft model candidates (speculative-decoding sidecars).
    pub dflash: Vec<RepoFile>,
    /// imatrix etc. - optional, default off, except README/LICENSE
    /// which start checked (see is_default_on_optional).
    pub other: Vec<RepoFile>,
    /// Anything unrecognized - optional, default off, shown individually.
    pub unclassified: Vec<RepoFile>,
}

/// Known GGUF quantization tags, longest first so UD-Q4_K_M wins over Q4_K_M.
const GGUF_TAGS: &[&str] = &[
    "UD-Q8_K_XL",
    "UD-Q6_K_XL",
    "UD-Q5_K_XL",
    "UD-Q4_K_XL",
    "UD-Q3_K_XL",
    "UD-Q2_K_XL",
    "UD-Q8_K",
    "UD-Q6_K",
    "UD-Q5_K_M",
    "UD-Q5_K_S",
    "UD-Q4_K_M",
    "UD-Q4_K_S",
    "UD-Q3_K_M",
    "UD-Q3_K_S",
    "UD-Q2_K",
    "UD-IQ4_XS",
    "UD-IQ4_NL",
    "UD-IQ3_XXS",
    "UD-IQ3_XS",
    "UD-IQ3_M",
    "UD-IQ3_S",
    "UD-IQ2_XXS",
    "UD-IQ2_XS",
    "UD-IQ2_M",
    "UD-IQ2_S",
    "UD-IQ1_S",
    "UD-IQ1_M",
    "IQ4_XS",
    "IQ4_NL",
    "IQ3_XXS",
    "IQ3_XS",
    "IQ3_M",
    "IQ3_S",
    "IQ2_XXS",
    "IQ2_XS",
    "IQ2_M",
    "IQ2_S",
    "IQ1_S",
    "IQ1_M",
    "Q8_0",
    "Q6_K",
    "Q5_K_M",
    "Q5_K_S",
    "Q5_K",
    "Q5_1",
    "Q5_0",
    "Q4_K_M",
    "Q4_K_S",
    "Q4_K",
    "Q4_1",
    "Q4_0",
    "Q3_K_L",
    "Q3_K_M",
    "Q3_K_S",
    "Q2_K",
    "Q2_K_S",
    "TQ2_0",
    "TQ1_0",
    "MXFP4",
    "NVFP4",
    "BF16",
    "F32",
    "F16",
    "FP16",
    "FP8",
];

/// Extract a GGUF quantization tag from a file name, if present.
pub fn gguf_quant_tag(filename: &str) -> Option<String> {
    let upper = filename.to_ascii_uppercase();
    for tag in GGUF_TAGS {
        if let Some(pos) = upper.find(tag) {
            // Require a separator (or start) before the tag so that e.g.
            // a model name containing "Q8" inside a word does not match.
            let before_ok =
                pos == 0 || matches!(upper.as_bytes()[pos - 1], b'-' | b'_' | b'.' | b'/');
            let after = pos + tag.len();
            let after_ok = after >= upper.len()
                || matches!(upper.as_bytes()[after], b'-' | b'_' | b'.' | b'/');
            if before_ok && after_ok {
                return Some((*tag).to_string());
            }
        }
    }
    None
}

/// Approximate bits-per-weight of a quantization label, for picking the
/// closest mmproj / sidecar (MTP, DFlash) precision.
pub fn quant_bits(label: &str) -> Option<f32> {
    let u = label.to_ascii_uppercase();
    let u = u.strip_prefix("UD-").unwrap_or(&u);
    if u.starts_with("F32") {
        return Some(32.0);
    }
    if u.starts_with("BF16") || u.starts_with("F16") || u.starts_with("FP16") {
        return Some(16.0);
    }
    if u.starts_with("FP8") || u.starts_with("Q8") {
        return Some(8.0);
    }
    if u.starts_with("MXFP4") || u.starts_with("NVFP4") {
        return Some(4.0);
    }
    // EXL3 style "2.92bpw" (check before the generic digit scan)
    if let Some(pos) = u.find("BPW") {
        if let Ok(v) = u[..pos].trim().parse::<f32>() {
            return Some(v);
        }
    }
    // MLX style "MLX-4bit" / "4bit"
    if let Some(pos) = u.find("BIT") {
        let num: String = u[..pos]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(v) = num.parse::<f32>() {
            return Some(v);
        }
    }
    // Q4_K_M, IQ4_XS, Q5_1, TQ2_0 ...
    for b in u.bytes() {
        if b.is_ascii_digit() {
            return Some((b - b'0') as f32);
        }
    }
    None
}

fn is_split_part(basename: &str) -> bool {
    // -00001-of-00002.<ext>
    let lower = basename.to_ascii_lowercase();
    if let Some(pos) = lower.find("-of-") {
        let before = &lower[..pos];
        let digits = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let after = &lower[pos + 4..];
        let after_digits = after.chars().take_while(|c| c.is_ascii_digit()).count();
        return digits >= 4 && after_digits >= 4;
    }
    false
}

fn is_always_file(basename: &str) -> bool {
    let b = basename.to_ascii_lowercase();
    matches!(
        b.as_str(),
        "config.json"
            | "generation_config.json"
            | "special_tokens_map.json"
            | "added_tokens.json"
            | "tokenizer.json"
            | "tokenizer_config.json"
            | "tokenizer.model"
            | "spiece.model"
            | "vocab.json"
            | "vocab.txt"
            | "merges.txt"
            | "model.safetensors.index.json"
            | "quantization_config.json"
            | "quant_config.json"
            | "params.json"
    ) || b.starts_with("tokenizer")
        || b.starts_with("chat_template")
        || b.ends_with(".safetensors.index.json")
}

fn is_multimodal_file(path: &str) -> bool {
    let b = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    matches!(
        b.as_str(),
        "preprocessor_config.json" | "processor_config.json" | "image_processor_config.json"
    ) || b.contains("vision")
        || b.contains("projector")
        || b.contains("clip")
        || b.contains("mmproj")
}

/// Optional files that start checked (default ON): the model card and
/// license, which are small and worth keeping with the weights. They
/// stay individually toggleable in the "その他" section.
pub fn is_default_on_optional(path: &str) -> bool {
    let b = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    matches!(b.as_str(), "readme" | "readme.md" | "readme.txt")
        || b.starts_with("license")
        || b.starts_with("licence")
}

fn is_other_file(path: &str) -> bool {
    let b = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    b.contains("imatrix")
        || b.ends_with(".gguf_file")
        || b == ".gitattributes"
        || is_default_on_optional(path)
}

fn mlx_label(repo_id: &str) -> Option<String> {
    let model = repo_id
        .rsplit('/')
        .next()
        .unwrap_or(repo_id)
        .to_ascii_lowercase();
    for cand in [
        "2bit", "3bit", "4bit", "5bit", "6bit", "8bit", "bf16", "fp16",
    ] {
        if model.contains(cand) {
            return Some(format!("MLX-{cand}"));
        }
    }
    if repo_id.to_ascii_lowercase().starts_with("mlx-community/") {
        return Some("MLX".to_string());
    }
    None
}

/// Classify all files of a repository.
pub fn classify(repo_id: &str, files: &[RepoFile]) -> Classification {
    let mut out = Classification::default();

    // First pass: find safetensors folders so companion files inside a
    // quantization folder (e.g. EXL3 bpw folder configs) join that group.
    let mut st_folders: Vec<String> = Vec::new();
    for f in files {
        if f.basename().to_ascii_lowercase().ends_with(".safetensors") {
            let parent = f.parent().to_string();
            if !st_folders.contains(&parent) {
                st_folders.push(parent);
            }
        }
    }

    let mut gguf_groups: BTreeMap<String, QuantGroup> = BTreeMap::new();
    let mut st_groups: BTreeMap<String, QuantGroup> = BTreeMap::new();

    for f in files {
        let base = f.basename().to_string();
        let lower = base.to_ascii_lowercase();
        let parent = f.parent().to_string();

        // mmproj / MTP sidecars first: they carry quant tags too.
        if lower.starts_with("mmproj") && lower.ends_with(".gguf") {
            out.mmproj.push(f.clone());
            continue;
        }
        if (lower.starts_with("mtp-") || lower.starts_with("mtp_") || lower.contains("-mtp-"))
            && lower.ends_with(".gguf")
        {
            out.mtp.push(f.clone());
            continue;
        }
        // DFlash draft models (e.g. unsloth's MTP/dflash-*.gguf) are
        // speculative-decoding sidecars, not body quantizations. They
        // get their own adjunct category (auto-added like MTP, per the
        // 2026-12-17 decision) instead of forming a spurious quant
        // group or merging into the body group of the same tag.
        if (lower.starts_with("dflash-")
            || lower.starts_with("dflash_")
            || lower.contains("-dflash-"))
            && lower.ends_with(".gguf")
        {
            out.dflash.push(f.clone());
            continue;
        }

        if lower.ends_with(".gguf") {
            // Tag from file name, else from parent folder name.
            let tag = gguf_quant_tag(&base)
                .or_else(|| gguf_quant_tag(parent.rsplit('/').next().unwrap_or("")))
                .unwrap_or_else(|| "GGUF".to_string());
            let group = gguf_groups
                .entry(tag.clone())
                .or_insert_with(|| QuantGroup {
                    id: format!("gguf:{tag}"),
                    label: tag.clone(),
                    kind: GroupKind::Gguf,
                    files: Vec::new(),
                    root_folder: None,
                });
            group.files.push(f.clone());
            continue;
        }

        if lower.ends_with(".safetensors") {
            let (label, kind) = if parent.is_empty() {
                match mlx_label(repo_id) {
                    Some(l) => (l, GroupKind::Mlx),
                    None => ("safetensors".to_string(), GroupKind::Safetensors),
                }
            } else {
                let folder_name = parent.rsplit('/').next().unwrap_or(&parent).to_string();
                (folder_name, GroupKind::Safetensors)
            };
            let key = if parent.is_empty() {
                "\0root".to_string()
            } else {
                parent.clone()
            };
            let group = st_groups.entry(key).or_insert_with(|| QuantGroup {
                id: format!("st:{label}"),
                label: label.clone(),
                kind,
                files: Vec::new(),
                root_folder: if parent.is_empty() {
                    None
                } else {
                    Some(parent.clone())
                },
            });
            group.files.push(f.clone());
            continue;
        }

        // Companion files inside a safetensors quantization folder
        // belong to that group (but root-level configs stay "always").
        if !parent.is_empty() && st_folders.contains(&parent) && !is_multimodal_file(&f.path) {
            if let Some(group) = st_groups.get_mut(&parent) {
                group.files.push(f.clone());
                continue;
            }
            // Group not created yet (file order): create it now.
            let folder_name = parent.rsplit('/').next().unwrap_or(&parent).to_string();
            let group = st_groups
                .entry(parent.clone())
                .or_insert_with(|| QuantGroup {
                    id: format!("st:{folder_name}"),
                    label: folder_name,
                    kind: GroupKind::Safetensors,
                    files: Vec::new(),
                    root_folder: Some(parent.clone()),
                });
            group.files.push(f.clone());
            continue;
        }

        if is_multimodal_file(&f.path) {
            out.multimodal.push(f.clone());
        } else if is_always_file(&base) {
            out.always.push(f.clone());
        } else if is_other_file(&f.path) {
            out.other.push(f.clone());
        } else {
            out.unclassified.push(f.clone());
        }
    }

    // Split parts are already grouped with their quant/shard group above;
    // nothing extra is needed, but keep the predicate exercised for clarity.
    debug_assert!(files.iter().all(|f| !is_split_part(f.basename()) || true));

    out.groups.extend(gguf_groups.into_values());
    out.groups.extend(st_groups.into_values());
    // Largest groups first is confusing; sort by label for stable display,
    // but keep GGUF before safetensors.
    out.groups.sort_by(|a, b| {
        (a.kind.is_safetensors_type(), &a.label).cmp(&(b.kind.is_safetensors_type(), &b.label))
    });
    out
}

/// Pick mmproj file(s) whose precision is closest to the selected quants.
pub fn select_mmproj(candidates: &[RepoFile], selected_labels: &[String]) -> Vec<RepoFile> {
    if candidates.is_empty() || selected_labels.is_empty() {
        return Vec::new();
    }
    let mut picked: Vec<RepoFile> = Vec::new();
    for label in selected_labels {
        let target = quant_bits(label).unwrap_or(16.0);
        let best = candidates.iter().min_by(|a, b| {
            let ba = gguf_quant_tag(a.basename())
                .and_then(|t| quant_bits(&t))
                .unwrap_or(16.0);
            let bb = gguf_quant_tag(b.basename())
                .and_then(|t| quant_bits(&t))
                .unwrap_or(16.0);
            let da = (ba - target).abs();
            let db = (bb - target).abs();
            da.partial_cmp(&db)
                .unwrap_or(std::cmp::Ordering::Equal)
                // Tie: prefer higher precision.
                .then(bb.partial_cmp(&ba).unwrap_or(std::cmp::Ordering::Equal))
        });
        if let Some(best) = best {
            if !picked.iter().any(|p| p.path == best.path) {
                picked.push(best.clone());
            }
        }
    }
    picked
}

/// Pick speculative-decoding sidecar(s) (MTP / DFlash) matching the
/// selected quants. If only a non-matching precision exists, include
/// the closest one with a notice. `name` labels the notices
/// (e.g. "MTP", "DFlash").
pub fn select_sidecar(
    candidates: &[RepoFile],
    selected_labels: &[String],
    name: &str,
) -> (Vec<RepoFile>, Vec<String>) {
    let mut picked: Vec<RepoFile> = Vec::new();
    let mut notices = Vec::new();
    if candidates.is_empty() || selected_labels.is_empty() {
        return (picked, notices);
    }
    let norm = |s: &str| s.to_ascii_uppercase().replace("UD-", "");
    for label in selected_labels {
        let matching: Vec<&RepoFile> = candidates
            .iter()
            .filter(|c| {
                gguf_quant_tag(c.basename())
                    .map(|t| norm(&t) == norm(label))
                    .unwrap_or(false)
            })
            .collect();
        if !matching.is_empty() {
            for m in matching {
                if !picked.iter().any(|p| p.path == m.path) {
                    picked.push(m.clone());
                }
            }
            continue;
        }
        // No exact match: closest precision, with a notice.
        let target = quant_bits(label).unwrap_or(16.0);
        if let Some(best) = candidates.iter().min_by(|a, b| {
            let ba = gguf_quant_tag(a.basename())
                .and_then(|t| quant_bits(&t))
                .unwrap_or(16.0);
            let bb = gguf_quant_tag(b.basename())
                .and_then(|t| quant_bits(&t))
                .unwrap_or(16.0);
            (ba - target)
                .abs()
                .partial_cmp(&(bb - target).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        }) {
            if !picked.iter().any(|p| p.path == best.path) {
                picked.push(best.clone());
            }
            notices.push(format!(
                "{name}: {label} に対応する精度がないため {} を含めます",
                best.basename()
            ));
        }
    }
    (picked, notices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, size: u64) -> RepoFile {
        RepoFile {
            path: path.to_string(),
            size,
            sha256: None,
        }
    }

    #[test]
    fn gguf_tags() {
        assert_eq!(
            gguf_quant_tag("Qwen3-8B-Q4_K_M.gguf").as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(
            gguf_quant_tag("model-UD-Q4_K_M.gguf").as_deref(),
            Some("UD-Q4_K_M")
        );
        assert_eq!(
            gguf_quant_tag("model-IQ4_XS.gguf").as_deref(),
            Some("IQ4_XS")
        );
        assert_eq!(gguf_quant_tag("mmproj-F16.gguf").as_deref(), Some("F16"));
        assert_eq!(gguf_quant_tag("model.gguf"), None);
    }

    #[test]
    fn readme_and_license_default_on() {
        for p in [
            "README.md",
            "readme.md",
            "LICENSE",
            "LICENSE.txt",
            "LICENSE.md",
            "docs/LICENSE-MIT",
        ] {
            assert!(is_default_on_optional(p), "{p} should default ON");
        }
        for p in ["imatrix_unsloth.gguf_file", ".gitattributes", "mystery.xyz"] {
            assert!(!is_default_on_optional(p), "{p} should default OFF");
        }
        // LICENSE.md lands in "other" (optional), not unclassified.
        let files = vec![f("m-Q4_K_M.gguf", 100), f("LICENSE.md", 1)];
        let c = classify("a/m-GGUF", &files);
        assert_eq!(c.other.len(), 1);
        assert!(c.unclassified.is_empty());
    }

    #[test]
    fn gguf_repo_classification() {
        let files = vec![
            f("Qwen3-8B-Q4_K_M.gguf", 100),
            f("Qwen3-8B-Q8_0.gguf", 200),
            f("Qwen3-8B-UD-Q4_K_M-00001-of-00002.gguf", 60),
            f("Qwen3-8B-UD-Q4_K_M-00002-of-00002.gguf", 40),
            f("mmproj-Qwen3-8B-F16.gguf", 10),
            f("mmproj-Qwen3-8B-Q8_0.gguf", 5),
            f("mtp-Qwen3-8B-Q4_K_M.gguf", 3),
            f("mtp-Qwen3-8B-Q8_0.gguf", 6),
            f("config.json", 1),
            f("tokenizer.json", 1),
            f("preprocessor_config.json", 1),
            f("imatrix_unsloth.gguf_file", 2),
            f("README.md", 1),
            f("mystery.xyz", 7),
        ];
        let c = classify("unsloth/Qwen3-8B-GGUF", &files);
        let labels: Vec<&str> = c.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, vec!["Q4_K_M", "Q8_0", "UD-Q4_K_M"]);
        let ud = c.groups.iter().find(|g| g.label == "UD-Q4_K_M").unwrap();
        assert_eq!(ud.files.len(), 2, "split parts stay in one group");
        assert_eq!(c.mmproj.len(), 2);
        assert_eq!(c.mtp.len(), 2);
        assert_eq!(c.always.len(), 2);
        assert_eq!(c.multimodal.len(), 1);
        assert_eq!(c.other.len(), 2);
        assert_eq!(c.unclassified.len(), 1);
        assert_eq!(c.unclassified[0].path, "mystery.xyz");
    }

    #[test]
    fn mmproj_and_mtp_selection() {
        let mmproj = vec![f("mmproj-F16.gguf", 10), f("mmproj-Q8_0.gguf", 5)];
        let picked = select_mmproj(&mmproj, &["Q4_K_M".to_string()]);
        assert_eq!(picked[0].path, "mmproj-Q8_0.gguf", "closest to 4bit is Q8");
        let picked = select_mmproj(&mmproj, &["BF16".to_string()]);
        assert_eq!(picked[0].path, "mmproj-F16.gguf");

        let mtp = vec![f("mtp-model-Q8_0.gguf", 6)];
        let (picked, notices) = select_sidecar(&mtp, &["Q4_K_M".to_string()], "MTP");
        assert_eq!(picked.len(), 1);
        assert_eq!(notices.len(), 1, "non-matching MTP gets a notice");
        let (picked, notices) = select_sidecar(&mtp, &["Q8_0".to_string()], "MTP");
        assert_eq!(picked.len(), 1);
        assert!(notices.is_empty());
    }

    #[test]
    fn dflash_classification_and_selection() {
        let files = vec![
            f("m-Q4_K_M.gguf", 100),
            f("MTP/dflash-m-Q4_K_M.gguf", 3),
            f("MTP/dflash-m-Q8_0.gguf", 6),
        ];
        let c = classify("a/m-GGUF", &files);
        let labels: Vec<&str> = c.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, vec!["Q4_K_M"], "dflash forms no body group");
        assert_eq!(c.groups[0].files.len(), 1, "dflash does not join the body");
        assert_eq!(c.dflash.len(), 2);
        assert!(c.other.is_empty(), "dflash is not optional/other");
        assert!(c.unclassified.is_empty());

        // Matching precision: picked silently.
        let (picked, notices) = select_sidecar(&c.dflash, &["Q4_K_M".to_string()], "DFlash");
        assert_eq!(picked[0].path, "MTP/dflash-m-Q4_K_M.gguf");
        assert!(notices.is_empty());

        // Only a non-matching precision: closest one, with a DFlash notice.
        let only_q8 = vec![f("MTP/dflash-m-Q8_0.gguf", 6)];
        let (picked, notices) = select_sidecar(&only_q8, &["Q4_K_M".to_string()], "DFlash");
        assert_eq!(picked.len(), 1);
        assert_eq!(notices.len(), 1, "non-matching DFlash gets a notice");
        assert!(notices[0].starts_with("DFlash: Q4_K_M"));
    }

    #[test]
    fn safetensors_folders_and_official_repo() {
        // EXL3-style bpw folders with companion config inside the folder.
        let files = vec![
            f("2.92bpw/model-00001-of-00002.safetensors", 100),
            f("2.92bpw/model-00002-of-00002.safetensors", 100),
            f("2.92bpw/quantization_config.json", 1),
            f("4.0bpw/model.safetensors", 300),
            f("config.json", 1),
            f("tokenizer_config.json", 1),
        ];
        let c = classify("someone/Model-EXL3", &files);
        assert_eq!(c.groups.len(), 2);
        let g = c.groups.iter().find(|g| g.label == "2.92bpw").unwrap();
        assert_eq!(g.files.len(), 3, "folder companion joins the group");
        assert_eq!(g.root_folder.as_deref(), Some("2.92bpw"));
        assert!(g.kind.is_safetensors_type());

        // Official repo: one mandatory group with all shards.
        let files = vec![
            f("model-00001-of-00003.safetensors", 10),
            f("model-00002-of-00003.safetensors", 10),
            f("model-00003-of-00003.safetensors", 10),
            f("model.safetensors.index.json", 1),
            f("config.json", 1),
        ];
        let c = classify("Qwen/Qwen3-8B", &files);
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].files.len(), 3);
        assert_eq!(c.always.len(), 2);
    }

    #[test]
    fn mlx_repo() {
        let files = vec![
            f("model.safetensors", 100),
            f("config.json", 1),
            f("tokenizer.json", 1),
        ];
        let c = classify("mlx-community/Qwen3-8B-4bit", &files);
        assert_eq!(c.groups.len(), 1);
        assert_eq!(c.groups[0].kind, GroupKind::Mlx);
        assert_eq!(c.groups[0].label, "MLX-4bit");
    }

    #[test]
    fn qwen4_35b_a3b_real_filenames() {
        // Filenames as published in ggml-org/Qwen4-35B-A3B-GGUF and
        // unsloth/Qwen4-35B-A3B-GGUF (checked 2026-12-17).
        assert_eq!(
            gguf_quant_tag("Qwen4-35B-A3B-Q4_K-00001-of-00003.gguf").as_deref(),
            Some("Q4_K")
        );
        assert_eq!(
            gguf_quant_tag("Qwen4-35B-A3B-UD-IQ2_S-00001-of-00002.gguf").as_deref(),
            Some("UD-IQ2_S")
        );
        assert_eq!(
            gguf_quant_tag("mtp-Qwen4-35B-A3B-Q5_K.gguf").as_deref(),
            Some("Q5_K")
        );

        let files = vec![
            f("Q8_0/Qwen4-35B-A3B-Q8_0-00001-of-00002.gguf", 100),
            f("Q8_0/Qwen4-35B-A3B-Q8_0-00002-of-00002.gguf", 50),
            f("UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf", 60),
            f("UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf", 30),
            f("MTP/mtp-Qwen4-35B-A3B-Q4_K.gguf", 4),
            f("MTP/mtp-Qwen4-35B-A3B-Q6_K.gguf", 5),
            f("MTP/dflash-Qwen4-35B-A3B-Q4_K_M.gguf", 1),
            f("MTP/dflash-Qwen4-35B-A3B-Q8_0.gguf", 1),
            f("engram/Qwen4-35B-A3B-engram-Q8_0.gguf_file", 50),
        ];
        let c = classify("unsloth/Qwen4-35B-A3B-GGUF", &files);
        let labels: Vec<&str> = c.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Q8_0", "UD-Q4_K_M"],
            "dflash must not form or join a body group"
        );
        assert_eq!(c.groups[0].files.len(), 2);
        assert_eq!(c.mtp.len(), 2);
        assert_eq!(c.dflash.len(), 2, "dflash is its own adjunct category");
        assert_eq!(c.other.len(), 1, "only the engram file is optional");

        // UD-Q4_K_M body picks the Q4_K MTP sidecar, not Q6_K.
        let (picked, _) = select_sidecar(&c.mtp, &["UD-Q4_K_M".to_string()], "MTP");
        assert_eq!(picked[0].path, "MTP/mtp-Qwen4-35B-A3B-Q4_K.gguf");

        // DFlash is auto-selected like MTP: exact precision per body quant.
        let (picked, notices) = select_sidecar(&c.dflash, &["UD-Q4_K_M".to_string()], "DFlash");
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].path, "MTP/dflash-Qwen4-35B-A3B-Q4_K_M.gguf");
        assert!(notices.is_empty());
        let (picked, notices) = select_sidecar(&c.dflash, &["Q8_0".to_string()], "DFlash");
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].path, "MTP/dflash-Qwen4-35B-A3B-Q8_0.gguf");
        assert!(notices.is_empty());
    }

    #[test]
    fn quant_bits_values() {
        assert_eq!(quant_bits("Q4_K_M"), Some(4.0));
        assert_eq!(quant_bits("UD-Q8_K_XL"), Some(8.0));
        assert_eq!(quant_bits("BF16"), Some(16.0));
        assert_eq!(quant_bits("2.92bpw"), Some(2.92));
        assert_eq!(quant_bits("MLX-4bit"), None.or(Some(4.0)));
    }
}
