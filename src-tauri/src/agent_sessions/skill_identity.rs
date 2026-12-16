use std::collections::BTreeSet;

pub const CLOVY_OBSIDIAN_SKILL_ID: &str = "clovy-obsidian";
/// The id a profile copied from a June-era install may still store or hold on
/// disk. It is read and mapped to the Clovy id, never written.
pub const LEGACY_OBSIDIAN_SKILL_ID: &str = "june-obsidian";

pub fn canonical_skill_id(skill_id: &str) -> &str {
    if skill_id == LEGACY_OBSIDIAN_SKILL_ID {
        CLOVY_OBSIDIAN_SKILL_ID
    } else {
        skill_id
    }
}

pub fn canonical_skill_ids<'a>(skill_ids: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    skill_ids
        .into_iter()
        .map(canonical_skill_id)
        .map(str::to_string)
        .collect()
}

/// Project stored alias settings once. An explicit canonical row always wins,
/// independently of database ordering; legacy rows remain read-only inputs.
pub fn write_skill_ids(skill_id: &str) -> Vec<&str> {
    vec![canonical_skill_id(skill_id)]
}
