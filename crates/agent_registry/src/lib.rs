use agentacle_core::{AgentStatus, DetectedAgent, Platform};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRule {
    pub id: String,
    pub name: String,
    pub paths: BTreeMap<String, Vec<String>>,
    pub config_files: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AgentRegistry {
    rules: Vec<AgentRule>,
}

impl AgentRegistry {
    pub fn builtin() -> Self {
        Self {
            rules: vec![
                rule(
                    "claude-code",
                    "Claude Code",
                    ["%USERPROFILE%\\.claude", "%APPDATA%\\Claude"],
                    ["~/.claude", "~/Library/Application Support/Claude"],
                    ["~/.claude", "~/.config/claude"],
                    ["settings.json", "config.json"],
                ),
                rule(
                    "codex",
                    "Codex CLI",
                    ["%USERPROFILE%\\.codex"],
                    ["~/.codex"],
                    ["~/.codex"],
                    ["auth.json", "config.toml", "config.json"],
                ),
                rule(
                    "gemini",
                    "Gemini CLI",
                    ["%USERPROFILE%\\.gemini"],
                    ["~/.gemini"],
                    ["~/.gemini"],
                    ["settings.json", ".env"],
                ),
                rule(
                    "cursor",
                    "Cursor",
                    ["%APPDATA%\\Cursor\\User"],
                    ["~/Library/Application Support/Cursor/User"],
                    ["~/.config/Cursor/User"],
                    ["settings.json"],
                ),
                rule(
                    "workbuddy",
                    "WorkBuddy",
                    ["%USERPROFILE%\\.workbuddy"],
                    ["~/.workbuddy"],
                    ["~/.workbuddy"],
                    ["models.json"],
                ),
                harness_rule(env::var("DSH_HOME").ok().as_deref()),
            ],
        }
    }

    pub fn new(rules: Vec<AgentRule>) -> Self {
        Self { rules }
    }

    pub fn detect(&self, platform: Platform) -> Vec<DetectedAgent> {
        self.rules
            .iter()
            .map(|rule| {
                let config_paths = self.candidate_paths(rule, platform);
                let active_config_path = config_paths
                    .iter()
                    .find(|path| match rule.id.as_str() {
                        "deepseek-harness" => path.is_file(),
                        _ => path.exists(),
                    })
                    .cloned();
                // WorkBuddy creates models.json only after the first custom model.
                let installed = active_config_path.is_some()
                    || (rule.id == "deepseek-harness"
                        && config_paths
                            .iter()
                            .any(|path| path.with_file_name("cordis.yml").is_file()))
                    || (rule.id == "workbuddy"
                        && config_paths.iter().any(|path| {
                            path.parent()
                                .is_some_and(|dir| dir.join("settings.json").is_file())
                        }));
                DetectedAgent {
                    agent_id: rule.id.clone(),
                    name: rule.name.clone(),
                    installed,
                    config_paths,
                    active_config_path,
                    version: None,
                    status: if installed {
                        AgentStatus::Detected
                    } else {
                        AgentStatus::NotFound
                    },
                }
            })
            .collect()
    }

    pub fn candidate_paths(&self, rule: &AgentRule, platform: Platform) -> Vec<PathBuf> {
        let key = match platform {
            Platform::Windows => "windows",
            Platform::Macos => "macos",
            Platform::Linux => "linux",
        };

        rule.paths
            .get(key)
            .into_iter()
            .flatten()
            .filter_map(|path| match rule.id.as_str() {
                "deepseek-harness" => harness_home(path),
                _ => expand_path(path),
            })
            .flat_map(|base| expand_config_files(&base, &rule.config_files))
            .collect()
    }
}

fn harness_rule(home: Option<&str>) -> AgentRule {
    let root = home.filter(|s| !s.trim().is_empty()).unwrap_or("~/.dsh");
    rule(
        "deepseek-harness",
        "DeepSeek Harness",
        [root],
        [root],
        [root],
        ["profiles/web/cordis.patch.yml"],
    )
}

// DSH_HOME is a literal filesystem path, not a Windows environment template.
fn harness_home(root: &str) -> Option<PathBuf> {
    if root == "~" {
        return dirs::home_dir();
    }
    if let Some(rest) = root.strip_prefix("~/").or_else(|| root.strip_prefix("~\\")) {
        return Some(dirs::home_dir()?.join(rest.trim_start_matches(['/', '\\'])));
    }
    std::path::absolute(root).ok()
}

fn expand_config_files(base: &Path, files: &[String]) -> Vec<PathBuf> {
    if files.is_empty() {
        return vec![base.to_path_buf()];
    }
    files.iter().map(|file| base.join(file)).collect()
}

pub fn expand_path(input: &str) -> Option<PathBuf> {
    let mut value = input.to_string();
    if value == "~" || value.starts_with("~/") || value.starts_with("~\\") {
        let home = dirs::home_dir()?;
        value = format!("{}{}", home.display(), &value[1..]);
    }

    value = expand_windows_env(&value);
    Some(PathBuf::from(value))
}

fn expand_windows_env(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            let mut name = String::new();
            while let Some(next) = chars.next() {
                if next == '%' {
                    break;
                }
                name.push(next);
            }
            if name.is_empty() {
                output.push('%');
            } else if let Ok(value) = env::var(&name) {
                output.push_str(&value);
            } else {
                output.push('%');
                output.push_str(&name);
                output.push('%');
            }
        } else {
            output.push(ch);
        }
    }
    output
}

fn rule<const W: usize, const M: usize, const L: usize, const C: usize>(
    id: &str,
    name: &str,
    windows: [&str; W],
    macos: [&str; M],
    linux: [&str; L],
    config_files: [&str; C],
) -> AgentRule {
    let mut by_platform = BTreeMap::new();
    by_platform.insert(
        "windows".into(),
        windows.iter().map(|path| path.to_string()).collect(),
    );
    by_platform.insert(
        "macos".into(),
        macos.iter().map(|path| path.to_string()).collect(),
    );
    by_platform.insert(
        "linux".into(),
        linux.iter().map(|path| path.to_string()).collect(),
    );
    AgentRule {
        id: id.to_string(),
        name: name.to_string(),
        paths: by_platform,
        config_files: config_files.iter().map(|file| file.to_string()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Windows path semantics (`;` separators, case-insensitive, `%VAR%`).
    #[cfg(windows)]
    #[test]
    fn expands_percent_environment_variables() {
        env::set_var("AGENTACLE_TEST_HOME", "C:\\Users\\Test");
        let expanded = expand_path("%AGENTACLE_TEST_HOME%\\.codex").unwrap();
        assert!(expanded.ends_with(".codex"));
        assert!(expanded.to_string_lossy().contains("Users"));
    }

    #[test]
    fn returns_not_found_for_missing_builtin_paths() {
        let registry = AgentRegistry::new(vec![AgentRule {
            id: "fake".into(),
            name: "Fake".into(),
            paths: BTreeMap::from([(
                "windows".into(),
                vec!["Z:\\definitely-missing-agentacle".into()],
            )]),
            config_files: vec!["settings.json".into()],
        }]);
        let detected = registry.detect(Platform::Windows);
        assert_eq!(detected[0].status, AgentStatus::NotFound);
    }

    #[test]
    fn detects_workbuddy_before_and_after_custom_model_setup() {
        let temp = tempfile::tempdir().unwrap();
        let registry = AgentRegistry::new(vec![rule(
            "workbuddy",
            "WorkBuddy",
            [temp.path().to_str().unwrap()],
            [],
            [],
            ["models.json"],
        )]);
        let detect = || registry.detect(Platform::Windows).remove(0);
        assert!(!detect().installed);
        std::fs::write(temp.path().join("settings.json"), "{}").unwrap();
        assert!(detect().installed);
        assert!(detect().active_config_path.is_none());
        let models = temp.path().join("models.json");
        std::fs::write(&models, "[]").unwrap();
        assert_eq!(detect().active_config_path, Some(models));
    }

    #[test]
    fn detects_harness_web_profile_and_honors_home_override() {
        let temp = tempfile::tempdir().unwrap();
        let mut rules = AgentRegistry::builtin().rules;
        rules.retain(|rule| rule.id == "deepseek-harness");
        assert_eq!(rules.len(), 1);
        rules[0].paths = harness_rule(temp.path().to_str()).paths;
        let registry = AgentRegistry::new(rules);
        let web = temp.path().join("profiles/web");
        std::fs::create_dir_all(&web).unwrap();
        let detect = || registry.detect(Platform::current()).remove(0);
        assert!(!detect().installed);
        std::fs::write(web.join("cordis.yml"), "[]").unwrap();
        assert!(detect().installed);
        assert!(detect().active_config_path.is_none());
        let patch = web.join("cordis.patch.yml");
        std::fs::write(&patch, "[]").unwrap();
        assert_eq!(detect().active_config_path, Some(patch));
        assert_eq!(harness_rule(Some("  ")).paths["linux"], ["~/.dsh"]);
        assert_eq!(
            harness_home("~/.dsh"),
            dirs::home_dir().map(|home| home.join(".dsh"))
        );
        assert!(harness_home("relative/%PATH%")
            .unwrap()
            .ends_with("relative/%PATH%"));
    }

    #[test]
    fn detects_codex_official_login_auth_file() {
        let temp = tempfile::tempdir().unwrap();
        let auth_path = temp.path().join("auth.json");
        std::fs::write(&auth_path, "{}").unwrap();
        let registry = AgentRegistry::new(vec![AgentRule {
            id: "codex".into(),
            name: "Codex CLI".into(),
            paths: BTreeMap::from([(
                "windows".into(),
                vec![temp.path().to_string_lossy().into_owned()],
            )]),
            config_files: vec![
                "auth.json".into(),
                "config.toml".into(),
                "config.json".into(),
            ],
        }]);

        let detected = registry.detect(Platform::Windows);

        assert!(detected[0].installed);
        assert_eq!(
            detected[0].active_config_path.as_deref(),
            Some(auth_path.as_path())
        );
    }
}
