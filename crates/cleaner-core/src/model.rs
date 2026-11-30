use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    DevCaches,
    Docker,
    StaleProjects,
    Windows,
    Wsl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    Safe,
    Review,
    Dangerous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "reason", rename_all = "camelCase")]
pub enum Availability {
    Available,
    NotInstalled,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub cleaner_id: String,
    pub label: String,
    pub path: Option<PathBuf>,
    pub size_bytes: u64,
    pub last_modified_ms: Option<i64>,
    pub risk: Risk,
    pub requires_admin: bool,
    #[serde(default)]
    pub meta: BTreeMap<String, String>,
}

impl Item {
    pub fn new(cleaner_id: &str, key: &str, label: impl Into<String>, size_bytes: u64, risk: Risk) -> Self {
        Item {
            id: format!("{cleaner_id}:{key}"),
            cleaner_id: cleaner_id.to_string(),
            label: label.into(),
            path: None,
            size_bytes,
            last_modified_ms: None,
            risk,
            requires_admin: false,
            meta: BTreeMap::new(),
        }
    }
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self
    }
    pub fn with_modified(mut self, ms: Option<i64>) -> Self {
        self.last_modified_ms = ms;
        self
    }
    pub fn admin(mut self) -> Self {
        self.requires_admin = true;
        self
    }
    pub fn with_meta(mut self, key: &str, value: impl Into<String>) -> Self {
        self.meta.insert(key.to_string(), value.into());
        self
    }
    pub fn meta(&self, key: &str) -> Option<&str> {
        self.meta.get(key).map(String::as_str)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanReport {
    pub cleaner_id: String,
    pub bytes_freed: u64,
    pub items_cleaned: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

impl CleanReport {
    pub fn new(cleaner_id: &str) -> Self {
        CleanReport { cleaner_id: cleaner_id.to_string(), ..Default::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanerInfo {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub warning: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn item_serializes_camel_case() {
        let item = Item::new("npm", "cache", "npm cache", 42, Risk::Safe)
            .with_path("/tmp/x")
            .with_meta("distro", "Ubuntu")
            .admin();
        let v = serde_json::to_value(&item).unwrap();
        assert_eq!(v["id"], "npm:cache");
        assert_eq!(v["cleanerId"], "npm");
        assert_eq!(v["sizeBytes"], 42);
        assert_eq!(v["risk"], "safe");
        assert_eq!(v["requiresAdmin"], true);
        assert_eq!(v["meta"]["distro"], "Ubuntu");
        assert_eq!(item.meta("distro"), Some("Ubuntu"));
    }

    #[test]
    fn availability_shape() {
        assert_eq!(serde_json::to_value(Availability::Available).unwrap(), json!({"state": "available"}));
        assert_eq!(
            serde_json::to_value(Availability::Unavailable("down".into())).unwrap(),
            json!({"state": "unavailable", "reason": "down"})
        );
    }

    #[test]
    fn category_names() {
        assert_eq!(serde_json::to_value(Category::DevCaches).unwrap(), "devCaches");
        assert_eq!(serde_json::to_value(Category::StaleProjects).unwrap(), "staleProjects");
    }
}
