//! 未合并索引（stage 1/2/3）解析：只读冲突状态，不读取或写回冲突结果文本。

use std::collections::HashMap;

use augit_core::git::GitConflictFileInfo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitConflictIndexEntry {
    pub relative_path: String,
    pub ancestor_object: Option<String>,
    pub yours_object: Option<String>,
    pub theirs_object: Option<String>,
    pub ancestor_mode: Option<String>,
    pub yours_mode: Option<String>,
    pub theirs_mode: Option<String>,
}

impl GitConflictIndexEntry {
    pub fn uses_only_regular_files(&self) -> bool {
        [
            self.ancestor_mode.as_deref(),
            self.yours_mode.as_deref(),
            self.theirs_mode.as_deref(),
        ]
        .into_iter()
        .flatten()
        .all(|mode| mode.starts_with("100"))
    }

    pub fn to_info(&self) -> GitConflictFileInfo {
        GitConflictFileInfo {
            relative_path: self.relative_path.clone(),
            has_ancestor: self.ancestor_object.is_some(),
            has_yours: self.yours_object.is_some(),
            has_theirs: self.theirs_object.is_some(),
        }
    }
}

#[derive(Default)]
struct ConflictBuilder {
    ancestor_object: Option<String>,
    yours_object: Option<String>,
    theirs_object: Option<String>,
    ancestor_mode: Option<String>,
    yours_mode: Option<String>,
    theirs_mode: Option<String>,
}

impl ConflictBuilder {
    fn set(&mut self, stage: i32, mode: &str, object_id: &str) -> bool {
        let (object, object_mode) = match stage {
            1 => (&mut self.ancestor_object, &mut self.ancestor_mode),
            2 => (&mut self.yours_object, &mut self.yours_mode),
            3 => (&mut self.theirs_object, &mut self.theirs_mode),
            _ => return false,
        };
        if object.is_some() || object_mode.is_some() {
            return false;
        }
        *object = Some(object_id.to_owned());
        *object_mode = Some(mode.to_owned());
        true
    }
}

/// 解析 `git ls-files --unmerged -z` 输出；畸形记录或重复 stage 返回 `None`。
pub fn parse_conflict_index(output: &str) -> Option<Vec<GitConflictIndexEntry>> {
    let mut builders: HashMap<String, (String, ConflictBuilder)> = HashMap::new();
    for record in output.split('\0').filter(|record| !record.is_empty()) {
        let tab = record.find('\t')?;
        if tab == 0 || tab == record.len() - 1 {
            return None;
        }
        let metadata: Vec<&str> = record[..tab].split_whitespace().collect();
        if metadata.len() != 3 || metadata[1].is_empty() {
            return None;
        }
        let stage = metadata[2].parse::<i32>().ok()?;
        if !(1..=3).contains(&stage) {
            return None;
        }
        let path = record[tab + 1..].replace('\\', "/");
        let key = path.to_lowercase();
        let entry = builders
            .entry(key)
            .or_insert_with(|| (path.clone(), ConflictBuilder::default()));
        if !entry.1.set(stage, metadata[0], metadata[1]) {
            return None;
        }
    }
    let mut entries: Vec<GitConflictIndexEntry> = builders
        .into_values()
        .map(|(relative_path, builder)| GitConflictIndexEntry {
            relative_path,
            ancestor_object: builder.ancestor_object,
            yours_object: builder.yours_object,
            theirs_object: builder.theirs_object,
            ancestor_mode: builder.ancestor_mode,
            yours_mode: builder.yours_mode,
            theirs_mode: builder.theirs_mode,
        })
        .collect();
    entries.sort_by(|left, right| {
        left.relative_path
            .to_lowercase()
            .cmp(&right.relative_path.to_lowercase())
    });
    Some(entries)
}
