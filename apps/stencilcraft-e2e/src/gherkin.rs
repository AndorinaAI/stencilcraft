//! A small Gherkin reader: `Feature:`, tags, `Scenario:` and `Given/When/Then/And/But` steps.
//! `Background`, outlines and tables are refused, so a scenario never silently loses a line.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: String,
    pub tags: Vec<String>,
    pub steps: Vec<String>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct Feature {
    pub name: String,
    pub path: PathBuf,
    pub scenarios: Vec<Scenario>,
}

/// Parses one `.feature` file.
pub fn parse(path: &Path, text: &str) -> Result<Feature, String> {
    let at = |line: usize, msg: &str| format!("{}:{line}: {msg}", path.display());
    let mut feature = Feature {
        name: String::new(),
        path: path.to_path_buf(),
        scenarios: Vec::new(),
    };
    let mut tags: Vec<String> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let (n, line) = (i + 1, raw.trim());
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('@') {
            tags.extend(
                line.split_whitespace()
                    .map(|t| t.trim_start_matches('@').to_string()),
            );
        } else if let Some(name) = line.strip_prefix("Feature:") {
            feature.name = name.trim().to_string();
            tags.clear();
        } else if let Some(name) = line.strip_prefix("Scenario:") {
            feature.scenarios.push(Scenario {
                name: name.trim().to_string(),
                tags: std::mem::take(&mut tags),
                steps: Vec::new(),
                line: n,
            });
        } else if ["Background", "Scenario Outline", "Examples", "|", "\"\"\""]
            .iter()
            .any(|p| line.starts_with(p))
        {
            return Err(at(
                n,
                "Background, outlines, tables and doc strings are not supported",
            ));
        } else if let Some(step) = ["Given ", "When ", "Then ", "And ", "But "]
            .iter()
            .find_map(|k| line.strip_prefix(k))
        {
            let scenario = feature
                .scenarios
                .last_mut()
                .ok_or_else(|| at(n, "a step before any Scenario"))?;
            scenario.steps.push(step.trim().to_string());
        } else if feature.scenarios.is_empty() {
            continue; // the free-text description under `Feature:`
        } else {
            return Err(at(n, &format!("cannot read `{line}`")));
        }
    }
    if feature.name.is_empty() {
        return Err(format!("{}: no Feature: line", path.display()));
    }
    Ok(feature)
}

/// Every `.feature` file directly under `dir`, in name order.
pub fn load_dir(dir: &Path) -> Result<Vec<Feature>, String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        // An entry that cannot be read is a failure, not a suite that is quietly smaller.
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "feature") {
            paths.push(path);
        }
    }
    paths.sort();
    paths
        .iter()
        .map(|p| {
            parse(
                p,
                &std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tags_scenarios_and_steps() {
        let text =
            "Feature: F\n  free text\n\n@weston @slow\nScenario: S\n  Given a\n  When b\n  And c\n";
        let f = parse(Path::new("x.feature"), text).unwrap();
        assert_eq!(f.name, "F");
        assert_eq!(f.scenarios[0].tags, ["weston", "slow"]);
        assert_eq!(f.scenarios[0].steps, ["a", "b", "c"]);
    }

    #[test]
    fn refuses_what_it_would_drop() {
        assert!(parse(Path::new("x"), "Feature: F\nBackground:\n").is_err());
        assert!(
            parse(
                Path::new("x"),
                "Feature: F\nScenario: S\n  Then x\n  | a |\n"
            )
            .is_err()
        );
        assert!(parse(Path::new("x"), "Scenario: S\n").is_err());
    }
}
