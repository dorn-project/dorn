use std::collections::BTreeMap;

use dorn_core::PackageName;
use toml::{Table, Value};

use crate::{Import, string, table};

pub(crate) struct Dependency {
    pub name: PackageName,
    pub req: semver::VersionReq,
    pub cfg: Option<String>,
    pub features: Vec<String>,
    pub default_features: bool,
}

pub(crate) struct Project {
    pub name: PackageName,
    pub version: semver::Version,
    pub deps: Vec<Dependency>,
}

impl Project {
    pub fn manifest(self, import: &Import) -> Table {
        let mut root = table([(
            "package",
            Value::Table(table([
                ("name", string(self.name)),
                ("version", string(self.version)),
            ])),
        )]);
        if !self.deps.is_empty() {
            root.insert(
                "registries".into(),
                Value::Table(table([(
                    &import.registry,
                    Value::Table(table([("url", string("./registry"))])),
                )])),
            );
        }
        let mut groups = BTreeMap::<_, Table>::new();
        for dep in self.deps {
            let mut data = dep.data("version");
            data.insert("registry".into(), string(&import.registry));
            groups
                .entry(dep.cfg)
                .or_default()
                .insert(dep.name.to_string(), Value::Table(data));
        }
        if let Some(deps) = groups.remove(&None) {
            root.insert("dependencies".into(), Value::Table(deps));
        }
        if !groups.is_empty() {
            root.insert(
                "target".into(),
                Value::Table(
                    groups
                        .into_iter()
                        .map(|(cfg, deps)| {
                            (
                                cfg.expect("target group"),
                                Value::Table(table([("dependencies", Value::Table(deps))])),
                            )
                        })
                        .collect(),
                ),
            );
        }
        root
    }
}

impl Dependency {
    pub fn data(&self, requirement: &str) -> Table {
        let mut data = table([(requirement, string(&self.req))]);
        if !self.features.is_empty() {
            data.insert(
                "features".into(),
                Value::Array(self.features.iter().map(string).collect()),
            );
        }
        if !self.default_features {
            data.insert("default-features".into(), Value::Boolean(false));
        }
        data
    }
}
