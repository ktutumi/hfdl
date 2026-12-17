//! Download plan construction: destination resolution including the
//! multi-quant separation rule from spec v1.

use crate::classify::{select_mmproj, select_sidecar, Classification, RepoFile};
use crate::config::{base_path_for, resolve_pattern};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct PlanEntry {
    pub source: RepoFile,
    pub dest: PathBuf,
    pub category: String,
}

#[derive(Debug, Default, Clone)]
pub struct Plan {
    pub entries: Vec<PlanEntry>,
    pub notices: Vec<String>,
    /// Distinct destination directories (for the confirmation screen).
    pub dest_dirs: Vec<PathBuf>,
}

impl Plan {
    pub fn total_size(&self) -> u64 {
        self.entries.iter().map(|e| e.source.size).sum()
    }
}

/// Destination directory for each selected group.
///
/// Rule: multiple quants + pattern without {quant} + safetensors-type
/// group => append a per-quant subfolder for that group so shards do not
/// mix. GGUF single files may coexist in one directory.
pub fn group_dest_dirs(
    base_dir: &str,
    pattern: &str,
    account: &str,
    model: &str,
    revision: &str,
    classification: &Classification,
    selected_groups: &[usize],
) -> Vec<PathBuf> {
    let base = base_path_for(base_dir);
    let pattern_has_quant = pattern.contains("{quant}");
    selected_groups
        .iter()
        .map(|&gi| {
            let group = &classification.groups[gi];
            let mut dir = base.join(resolve_pattern(
                pattern,
                account,
                model,
                Some(&group.label),
                revision,
            ));
            if selected_groups.len() > 1 && !pattern_has_quant && group.kind.is_safetensors_type() {
                dir = dir.join(&group.label);
            }
            dir
        })
        .collect()
}

fn relative_dest(file: &RepoFile, root_folder: Option<&str>) -> PathBuf {
    let path = match root_folder {
        Some(root) => file
            .path
            .strip_prefix(&format!("{root}/"))
            .unwrap_or(&file.path),
        None => file.basename(),
    };
    PathBuf::from(path)
}

/// Build the full download plan for the current selection.
/// `selected_optional` holds individually checked other/unclassified files.
pub fn build_plan(
    base_dir: &str,
    pattern: &str,
    account: &str,
    model: &str,
    revision: &str,
    classification: &Classification,
    selected_groups: &[usize],
    selected_optional: &[RepoFile],
) -> Plan {
    let mut plan = Plan::default();
    let dirs = group_dest_dirs(
        base_dir,
        pattern,
        account,
        model,
        revision,
        classification,
        selected_groups,
    );
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut push = |plan: &mut Plan, file: &RepoFile, dest: PathBuf, category: &str| {
        if seen.insert(dest.clone()) {
            plan.entries.push(PlanEntry {
                source: file.clone(),
                dest,
                category: category.to_string(),
            });
        }
    };

    // Quant group files go to their group's directory.
    for (i, &gi) in selected_groups.iter().enumerate() {
        let group = &classification.groups[gi];
        for file in &group.files {
            let dest = dirs[i].join(relative_dest(file, group.root_folder.as_deref()));
            push(&mut plan, file, dest, &group.label);
        }
    }

    // Auto-added files go to every distinct group directory so each
    // downloaded quant is usable standalone.
    let labels: Vec<String> = selected_groups
        .iter()
        .map(|&gi| classification.groups[gi].label.clone())
        .collect();
    let mmproj = select_mmproj(&classification.mmproj, &labels);
    let (mtp, mtp_notices) = select_sidecar(&classification.mtp, &labels, "MTP");
    plan.notices.extend(mtp_notices);
    let (dflash, dflash_notices) = select_sidecar(&classification.dflash, &labels, "DFlash");
    plan.notices.extend(dflash_notices);

    let mut distinct_dirs: Vec<PathBuf> = Vec::new();
    for d in &dirs {
        if !distinct_dirs.contains(d) {
            distinct_dirs.push(d.clone());
        }
    }
    if distinct_dirs.is_empty() {
        distinct_dirs.push(
            base_path_for(base_dir).join(resolve_pattern(pattern, account, model, None, revision)),
        );
    }

    let auto: Vec<(&RepoFile, &str)> = classification
        .always
        .iter()
        .map(|f| (f, "常時"))
        .chain(
            classification
                .multimodal
                .iter()
                .map(|f| (f, "マルチモーダル")),
        )
        .chain(mmproj.iter().map(|f| (f, "マルチモーダル(mmproj)")))
        .chain(mtp.iter().map(|f| (f, "MTP")))
        .chain(dflash.iter().map(|f| (f, "DFlash")))
        .collect();
    for dir in &distinct_dirs {
        for (file, category) in &auto {
            // Keep subpaths for auto files (e.g. vision/...) except at root.
            let rel = if file.parent().is_empty() {
                PathBuf::from(file.basename())
            } else {
                PathBuf::from(&file.path)
            };
            push(&mut plan, file, dir.join(rel), category);
        }
    }

    // Optional files go to the primary directory only.
    for file in selected_optional {
        let dest = distinct_dirs[0].join(file.basename());
        push(&mut plan, file, dest, "任意");
    }

    plan.dest_dirs = distinct_dirs;
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::classify;

    fn f(path: &str, size: u64) -> RepoFile {
        RepoFile {
            path: path.to_string(),
            size,
            sha256: None,
        }
    }

    #[test]
    fn gguf_multi_quant_coexists() {
        let files = vec![
            f("m-Q4_K_M.gguf", 10),
            f("m-Q8_0.gguf", 20),
            f("mmproj-F16.gguf", 5),
            f("config.json", 1),
        ];
        let c = classify("a/m-GGUF", &files);
        let plan = build_plan(
            "/tmp/models",
            "{account}/{model}",
            "a",
            "m-GGUF",
            "main",
            &c,
            &[0, 1],
            &[],
        );
        assert_eq!(plan.dest_dirs, vec![PathBuf::from("/tmp/models/a/m-GGUF")]);
        assert_eq!(
            plan.entries.len(),
            4,
            "2 quants + mmproj + config, no duplicates"
        );
    }

    #[test]
    fn safetensors_multi_quant_separates() {
        let files = vec![
            f("2.92bpw/model.safetensors", 10),
            f("4.0bpw/model.safetensors", 20),
            f("config.json", 1),
            f("tokenizer.json", 1),
        ];
        let c = classify("a/m-EXL3", &files);
        let plan = build_plan(
            "/tmp/models",
            "{account}/{model}",
            "a",
            "m-EXL3",
            "main",
            &c,
            &[0, 1],
            &[],
        );
        assert_eq!(plan.dest_dirs.len(), 2);
        assert!(plan.dest_dirs[0].ends_with("2.92bpw"));
        assert!(plan.dest_dirs[1].ends_with("4.0bpw"));
        // config/tokenizer copied into each quant dir; folder prefix stripped.
        let dests: Vec<String> = plan
            .entries
            .iter()
            .map(|e| e.dest.display().to_string())
            .collect();
        assert!(dests.contains(&"/tmp/models/a/m-EXL3/2.92bpw/model.safetensors".to_string()));
        assert!(dests.contains(&"/tmp/models/a/m-EXL3/2.92bpw/config.json".to_string()));
        assert!(dests.contains(&"/tmp/models/a/m-EXL3/4.0bpw/config.json".to_string()));
    }

    #[test]
    fn pattern_with_quant_and_double_dash() {
        let files = vec![f("2.92bpw/model.safetensors", 10), f("config.json", 1)];
        let c = classify("a/m", &files);
        let plan = build_plan(
            "/tmp/models",
            "{account}--{model}/{quant}",
            "a",
            "m",
            "main",
            &c,
            &[0],
            &[],
        );
        assert_eq!(
            plan.dest_dirs,
            vec![PathBuf::from("/tmp/models/a--m/2.92bpw")]
        );
    }

    #[test]
    fn destination_uses_selected_base_dir() {
        let files = vec![f("m-Q4_K_M.gguf", 10), f("config.json", 1)];
        let c = classify("a/m-GGUF", &files);
        // A non-default registered base dir is honored verbatim.
        let plan = build_plan(
            "/data/models",
            "{account}/{model}",
            "a",
            "m-GGUF",
            "main",
            &c,
            &[0],
            &[],
        );
        assert_eq!(plan.dest_dirs, vec![PathBuf::from("/data/models/a/m-GGUF")]);
        assert!(plan
            .entries
            .iter()
            .all(|e| e.dest.starts_with("/data/models/a/m-GGUF")));
    }

    #[test]
    fn mtp_notice_in_plan() {
        let files = vec![
            f("m-Q4_K_M.gguf", 10),
            f("mtp-m-Q8_0.gguf", 3),
            f("config.json", 1),
        ];
        let c = classify("a/m-GGUF", &files);
        let plan = build_plan(
            "/tmp/models",
            "{account}/{model}",
            "a",
            "m-GGUF",
            "main",
            &c,
            &[0],
            &[],
        );
        assert_eq!(plan.notices.len(), 1);
        assert!(plan.entries.iter().any(|e| e.category == "MTP"));
    }

    #[test]
    fn dflash_auto_added_like_mtp() {
        let files = vec![
            f("m-Q4_K_M.gguf", 10),
            f("m-Q8_0.gguf", 20),
            f("MTP/dflash-m-Q4_K_M.gguf", 3),
            f("MTP/dflash-m-Q8_0.gguf", 6),
            f("config.json", 1),
        ];
        let c = classify("a/m-GGUF", &files);
        // Groups sorted by label: Q4_K_M, Q8_0. Per-quant folders via
        // {quant} so each auto-added file lands in every quant dir.
        let plan = build_plan(
            "/tmp/models",
            "{account}/{model}/{quant}",
            "a",
            "m-GGUF",
            "main",
            &c,
            &[0, 1],
            &[],
        );
        assert!(plan.notices.is_empty(), "both precisions match exactly");
        let dflash: Vec<&PlanEntry> = plan
            .entries
            .iter()
            .filter(|e| e.category == "DFlash")
            .collect();
        assert_eq!(
            dflash.len(),
            4,
            "2 picked dflash files copied into both quant dirs, like MTP"
        );
        let dests: Vec<String> = dflash
            .iter()
            .map(|e| e.dest.display().to_string())
            .collect();
        assert!(dests.contains(&"/tmp/models/a/m-GGUF/Q4_K_M/MTP/dflash-m-Q4_K_M.gguf".to_string()));
        assert!(dests.contains(&"/tmp/models/a/m-GGUF/Q8_0/MTP/dflash-m-Q8_0.gguf".to_string()));

        // Non-matching precision only: included with a DFlash notice.
        let files = vec![
            f("m-Q4_K_M.gguf", 10),
            f("MTP/dflash-m-Q8_0.gguf", 6),
            f("config.json", 1),
        ];
        let c = classify("a/m-GGUF", &files);
        let plan = build_plan(
            "/tmp/models",
            "{account}/{model}",
            "a",
            "m-GGUF",
            "main",
            &c,
            &[0],
            &[],
        );
        assert_eq!(plan.notices.len(), 1);
        assert!(plan.notices[0].starts_with("DFlash: Q4_K_M"));
        assert!(plan.entries.iter().any(|e| e.category == "DFlash"));
    }
}
