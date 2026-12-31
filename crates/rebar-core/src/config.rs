/*! `rebar.toml`. every key has a default, so a project with an `assets/`
folder and a creator needs nothing else. the file holds no secret: the API
key comes from the environment or the OS keychain, see `auth`. */

use crate::cloud::assets::archivable;
use crate::scan::Kind;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

pub const FILE: &str = "rebar.toml";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub experience: Experience,
    /// per-environment overrides of `[experience]`, such as `[env.prod]`.
    #[serde(default)]
    pub env: BTreeMap<String, Experience>,
    #[serde(default)]
    pub assets: Assets,
    #[serde(default)]
    pub codegen: Codegen,
    #[serde(default)]
    pub passes: BTreeMap<String, Pass>,
    #[serde(default)]
    pub products: BTreeMap<String, Product>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Experience {
    pub universe: Option<u64>,
    pub creator: Option<Creator>,
}

/// who owns the uploads. the API key must belong to the same user or group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Creator {
    User(u64),
    Group(u64),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assets {
    /// folders, or globs such as `"art/**/*.png"`, relative to the project.
    #[serde(default = "default_paths")]
    pub paths: Vec<String>,
    /// globs of files to leave out, relative to the project.
    #[serde(default)]
    pub exclude: Vec<String>,
    /// fill the colour of transparent pixels from their neighbours, so edges do not darken when Roblox scales an image.
    #[serde(default = "yes")]
    pub bleed: bool,
    /// the Robux to accept for an upload that costs some, such as long audio.
    pub expected_price: Option<u64>,
    /** assets on Roblox already, by the key they get in the generated code:
    `"sounds/theme.ogg" = 123`. tables nest, and a `web.toml` in an asset
    folder holds the same; see [`Web`]. */
    #[serde(default)]
    pub web: BTreeMap<String, Web>,
    /// per-file settings, the first matching rule wins.
    #[serde(default)]
    pub rules: Vec<Rule>,
    /** archive the asset of a file that leaves the project. Open Cloud has
    no delete for assets; an archived asset stops loading in experiences
    until it is restored. off, rebar only stops tracking it. a kind that
    Roblox does not archive is never archived; see [`Assets::archives`]. */
    #[serde(default = "yes")]
    pub archive_removed: bool,
}

impl Assets {
    /// whether a removed asset of `kind`, a name from rebar.lock, is archived. if not, rebar only stops tracking it.
    pub fn archives(&self, kind: &str) -> bool {
        self.archive_removed && Kind::from_name(kind).is_some_and(archivable)
    }
}

impl Default for Assets {
    fn default() -> Self {
        Assets {
            paths: default_paths(),
            exclude: Vec::new(),
            bleed: true,
            expected_price: None,
            web: BTreeMap::new(),
            rules: Vec::new(),
            archive_removed: true,
        }
    }
}

/** one entry of a table of assets that are on Roblox already. a number is
the ID of an asset, and its key is the key in the generated code. a table
holds more entries, with its name as a folder of their keys. the entry
`kind` of a table is a string: the kind of each asset in that table and in
the tables below it, for keys with no extension to tell it. */
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    untagged,
    expecting = "an asset ID, a table of asset IDs, or `kind = \"...\"`"
)]
pub enum Web {
    Id(u64),
    Kind(String),
    Table(BTreeMap<String, Web>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// glob relative to the project, such as `"assets/ui/**"`.
    pub glob: String,
    pub bleed: Option<bool>,
    /// the description of the asset on Roblox.
    pub description: Option<String>,
    /// `"model"` or `"animation"`, for an `.rbxm` that rebar classifies wrong.
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// one table per folder: `assets.images.icons.sword`.
    #[default]
    Nested,
    /// one key per path: `assets.images["icons/sword.png"]`.
    Flat,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Codegen {
    /// the generated module, without its extension.
    #[serde(default = "default_output")]
    pub output: String,
    #[serde(default)]
    pub style: Style,
    /// also write a `.d.ts` for roblox-ts.
    #[serde(default)]
    pub typescript: bool,
    /// wrap each asset in `Content.fromUri(...)`.
    #[serde(default)]
    pub content: bool,
    /// drop file extensions from keys. the flat style keeps them unless this is set.
    pub strip_extensions: Option<bool>,
    /** write each model as a function that returns a copy of the model, in
    place of its ID. the first call loads it with `InsertService:LoadAsset`,
    so it runs on the server only. */
    #[serde(default)]
    pub model_instances: bool,
    /// the RenderFidelity of each MeshPart in a model instance. unset keeps the value in the file.
    pub render_fidelity: Option<RenderFidelity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum RenderFidelity {
    Automatic,
    Precise,
    Performance,
}

impl RenderFidelity {
    pub fn name(self) -> &'static str {
        match self {
            RenderFidelity::Automatic => "Automatic",
            RenderFidelity::Precise => "Precise",
            RenderFidelity::Performance => "Performance",
        }
    }
}

impl Default for Codegen {
    fn default() -> Self {
        Codegen {
            output: default_output(),
            style: Style::default(),
            typescript: false,
            content: false,
            strip_extensions: None,
            model_instances: false,
            render_fidelity: None,
        }
    }
}

impl Codegen {
    pub fn strips_extensions(&self) -> bool {
        self.strip_extensions.unwrap_or(self.style == Style::Nested)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pass {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Robux. no price puts the pass off sale.
    pub price: Option<u64>,
    /// a file under an assets path, such as `"assets/icons/vip.png"`.
    pub icon: Option<String>,
    /// let Roblox set prices per region and test price points.
    #[serde(default)]
    pub managed_pricing: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Robux. no price puts the product off sale.
    pub price: Option<u64>,
    pub icon: Option<String>,
    /// let Roblox set prices per region and test price points.
    #[serde(default)]
    pub managed_pricing: bool,
}

fn default_paths() -> Vec<String> {
    vec!["assets".to_string()]
}

fn default_output() -> String {
    "src/shared/assets".to_string()
}

fn yes() -> bool {
    true
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("no {FILE} in {0}; run `rebar init`")]
    Missing(String),
    #[error("could not read {FILE}: {0}")]
    Io(#[from] std::io::Error),
    #[error("{FILE} is not valid: {0}")]
    Parse(#[from] toml::de::Error),
    #[error(
        "{FILE} has no creator for the {0} environment; set `creator` under [experience] or [env.{0}]"
    )]
    NoCreator(String),
    #[error(
        "{FILE} has no universe for the {0} environment, and passes or products need one; set `universe` under [experience] or [env.{0}]"
    )]
    NoUniverse(String),
}

impl Config {
    pub fn load(dir: &Path) -> Result<Config, ConfigError> {
        match std::fs::read_to_string(dir.join(FILE)) {
            Ok(text) => Config::parse(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(ConfigError::Missing(dir.display().to_string()))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        Ok(toml::from_str(text)?)
    }

    /// `[experience]` with the keys of `[env.<name>]` on top.
    pub fn experience(&self, env: &str) -> Experience {
        let over = self.env.get(env).cloned().unwrap_or_default();
        Experience {
            universe: over.universe.or(self.experience.universe),
            creator: over.creator.or(self.experience.creator),
        }
    }

    pub fn creator(&self, env: &str) -> Result<Creator, ConfigError> {
        self.experience(env)
            .creator
            .ok_or_else(|| ConfigError::NoCreator(env.to_string()))
    }

    /// the universe, which only passes and products need.
    pub fn universe(&self, env: &str) -> Result<Option<u64>, ConfigError> {
        let universe = self.experience(env).universe;
        if universe.is_none() && !(self.passes.is_empty() && self.products.is_empty()) {
            return Err(ConfigError::NoUniverse(env.to_string()));
        }
        Ok(universe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_example_parses() {
        let config = Config::parse(
            r#"
            [experience]
            universe = 123456789
            creator = { group = 987654 }

            [env.prod]
            universe = 555

            [passes.vip]
            name = "VIP"
            description = "Extra perks"
            price = 499
            icon = "assets/icons/vip.png"

            [products.coins_100]
            name = "100 Coins"
            price = 49
            "#,
        )
        .unwrap();
        assert_eq!(config.creator("dev").unwrap(), Creator::Group(987654));
        assert_eq!(config.universe("dev").unwrap(), Some(123456789));
        assert_eq!(config.universe("prod").unwrap(), Some(555));
        assert_eq!(config.creator("prod").unwrap(), Creator::Group(987654));
        assert_eq!(config.passes["vip"].price, Some(499));
        assert_eq!(config.assets.paths, vec!["assets"]);
        assert!(config.codegen.strips_extensions());
    }

    #[test]
    fn an_empty_file_is_a_valid_config() {
        let config = Config::parse("").unwrap();
        assert!(matches!(
            config.creator("dev"),
            Err(ConfigError::NoCreator(_))
        ));
        assert_eq!(config.universe("dev").unwrap(), None);
    }

    #[test]
    fn a_typo_is_an_error() {
        assert!(Config::parse("[codegen]\nstlye = \"flat\"").is_err());
    }

    #[test]
    fn passes_without_a_universe_are_an_error() {
        let config = Config::parse("[passes.vip]\nname = \"VIP\"").unwrap();
        assert!(matches!(
            config.universe("dev"),
            Err(ConfigError::NoUniverse(_))
        ));
    }
}
