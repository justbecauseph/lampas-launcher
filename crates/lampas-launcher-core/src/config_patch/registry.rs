use anyhow::bail;

use super::adapters::{
    ini::IniConfigAdapter, json::JsonConfigAdapter, properties::PropertiesConfigAdapter,
    text::TextConfigAdapter, toml::TomlConfigAdapter, yaml::YamlConfigAdapter,
};
use super::types::ConfigPatchAdapter;

pub struct AdapterRegistry;

impl AdapterRegistry {
    pub fn get(name: &str) -> anyhow::Result<Box<dyn ConfigPatchAdapter>> {
        match name {
            "json" | "jsonc" => Ok(Box::new(JsonConfigAdapter)),
            "yaml" => Ok(Box::new(YamlConfigAdapter)),
            "properties" => Ok(Box::new(PropertiesConfigAdapter)),
            "ini" => Ok(Box::new(IniConfigAdapter)),
            "text" => Ok(Box::new(TextConfigAdapter)),
            "toml" => Ok(Box::new(TomlConfigAdapter)),
            "json5" => bail!(
                "Adapter 'json5' is currently unsupported: safe comment/formatting preservation cannot be guaranteed."
            ),
            other => bail!("Unsupported config patch adapter '{other}'."),
        }
    }

    pub fn has(name: &str) -> bool {
        matches!(
            name,
            "json" | "jsonc" | "yaml" | "properties" | "ini" | "text" | "toml"
        )
    }
}
