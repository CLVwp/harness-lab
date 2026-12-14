//! Le registre d'outils : le pont entre "outils du harness" et "tools JSON du
//! provider". Un seul endroit pour la liste envoyee au modele, la recherche par
//! nom, et le refus des doublons (deux outils du meme nom = dispatch imprevisible).

pub mod bash;
pub mod diff;
pub mod fs;
pub mod search;
pub mod types;

pub use bash::{Bash, ShellResult, run_shell};
pub use fs::{DeleteFile, EditFile, ListDir, ReadFile, WriteFile};
pub use search::{Glob, Grep, glob_to_regexp};
pub use types::{
    BashRecord, Tool, ToolContext, ToolResult, display_path, resolve_inside, truncate,
};

use harness_core::types::ToolSpec;
use std::collections::HashMap;

pub struct ToolRegistry {
    tools: Vec<Box<dyn Tool>>,
    by_name: HashMap<String, usize>,
}

impl ToolRegistry {
    /// Refuse un doublon : deux outils du meme nom rendraient le dispatch
    /// dependant de l'ordre d'insertion, donc imprevisible.
    pub fn new(tools: Vec<Box<dyn Tool>>) -> Result<Self, String> {
        let mut by_name = HashMap::new();
        for (index, tool) in tools.iter().enumerate() {
            if by_name.insert(tool.name().to_string(), index).is_some() {
                return Err(format!("outil duplique: {}", tool.name()));
            }
        }
        Ok(Self { tools, by_name })
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.by_name
            .get(name)
            .map(|index| self.tools[*index].as_ref())
    }

    pub fn names(&self) -> Vec<String> {
        self.tools
            .iter()
            .map(|tool| tool.name().to_string())
            .collect()
    }

    pub fn tools(&self) -> &[Box<dyn Tool>] {
        &self.tools
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .map(|tool| ToolSpec {
                name: tool.name().to_string(),
                description: tool.description().to_string(),
                parameters: tool.parameters(),
            })
            .collect()
    }

    /// Ligne de documentation par outil : `nom  lecture/ecriture  description`.
    pub fn describe(&self) -> Vec<String> {
        self.tools
            .iter()
            .map(|tool| {
                let kind = if tool.read_only() {
                    "lecture "
                } else {
                    "ecriture"
                };
                format!("  {:<12} {kind}  {}", tool.name(), tool.description())
            })
            .collect()
    }
}

pub fn default_tools() -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ReadFile),
        Box::new(WriteFile),
        Box::new(EditFile),
        Box::new(DeleteFile),
        Box::new(ListDir),
        Box::new(Glob),
        Box::new(Grep),
        Box::new(Bash),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_registre_refuse_les_doublons_et_expose_les_specs() {
        let registry = ToolRegistry::new(default_tools()).expect("registre");
        assert_eq!(registry.names().len(), 8);
        same_names(&registry);
        let specs = registry.specs();
        assert_eq!(specs.len(), 8);
        assert!(
            specs.iter().all(|s| s.parameters.get("type").is_some()),
            "chaque outil a un schema JSON"
        );
        assert!(registry.get("bash").is_some());
        assert!(registry.get("nope").is_none());

        let dup = ToolRegistry::new(vec![Box::new(ReadFile), Box::new(ReadFile)]);
        assert!(
            dup.is_err(),
            "un doublon doit etre refuse a la construction"
        );
    }

    fn same_names(registry: &ToolRegistry) {
        let mut names = registry.names();
        names.sort();
        let mut expected = vec![
            "bash",
            "delete_file",
            "edit_file",
            "glob",
            "grep",
            "list_dir",
            "read_file",
            "write_file",
        ];
        expected.sort_unstable();
        assert_eq!(names, expected);
    }
}
