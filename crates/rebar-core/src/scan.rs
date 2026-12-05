/*! the walk of the asset paths: each file with its kind, hash and the key
it gets in the generated code. the bytes are read once here for the hash,
and again at upload, so a large project does not hold every file in memory. */

use crate::config::{Assets, Rule};
use crate::lock::hash;
use globset::{Glob, GlobMatcher, GlobSet, GlobSetBuilder};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Image,
    Audio,
    Video,
    Model,
    Animation,
}

impl Kind {
    /// the name in rebar.lock and in messages.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Image => "image",
            Kind::Audio => "audio",
            Kind::Video => "video",
            Kind::Model => "model",
            Kind::Animation => "animation",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        [
            Kind::Image,
            Kind::Audio,
            Kind::Video,
            Kind::Model,
            Kind::Animation,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }

    /// the top-level table of the generated module.
    pub fn group(self) -> &'static str {
        match self {
            Kind::Image => "images",
            Kind::Audio => "sounds",
            Kind::Video => "videos",
            Kind::Model => "models",
            Kind::Animation => "animations",
        }
    }

    /// the `assetType` of the Open Cloud Assets API.
    pub fn asset_type(self) -> &'static str {
        match self {
            Kind::Image => "Image",
            Kind::Audio => "Audio",
            Kind::Video => "Video",
            Kind::Model => "Model",
            Kind::Animation => "Animation",
        }
    }
}

/// the kind and MIME type of a file extension, any case. `None` for a file rebar does not upload.
pub fn classify(extension: &str) -> Option<(Kind, &'static str)> {
    Some(match extension.to_ascii_lowercase().as_str() {
        // an SVG uploads as the PNG that rebar renders from it
        "png" | "svg" => (Kind::Image, "image/png"),
        "jpg" | "jpeg" => (Kind::Image, "image/jpeg"),
        "bmp" => (Kind::Image, "image/bmp"),
        "tga" => (Kind::Image, "image/tga"),
        "mp3" => (Kind::Audio, "audio/mpeg"),
        "ogg" => (Kind::Audio, "audio/ogg"),
        "flac" => (Kind::Audio, "audio/flac"),
        "wav" => (Kind::Audio, "audio/wav"),
        "mp4" => (Kind::Video, "video/mp4"),
        "mov" => (Kind::Video, "video/mov"),
        "fbx" => (Kind::Model, "model/fbx"),
        "gltf" => (Kind::Model, "model/gltf+json"),
        "glb" => (Kind::Model, "model/gltf-binary"),
        // `scan` reads the file to tell a model from an animation
        "rbxm" | "rbxmx" => (Kind::Model, "model/x-rbxm"),
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    /// path from the project, `/` separated. the key in rebar.lock.
    pub path: String,
    /// path from the input folder, `/` separated. the key in the generated code.
    pub key: String,
    pub kind: Kind,
    pub mime: &'static str,
    pub hash: String,
    pub size: u64,
    pub bleed: bool,
    pub description: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("invalid glob '{glob}': {source}")]
    Glob {
        glob: String,
        source: globset::Error,
    },
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("rule for '{glob}' sets kind '{kind}'; use model or animation")]
    RuleKind { glob: String, kind: String },
}

/// an asset path split into the folder to walk and the files to take from it.
struct Input {
    root: String,
    matcher: Option<GlobMatcher>,
}

fn input(path: &str) -> Result<Input, ScanError> {
    let path = path.trim_end_matches('/');
    let glob_at = path.find(['*', '?', '[', '{']);
    let Some(at) = glob_at else {
        return Ok(Input {
            root: path.to_string(),
            matcher: None,
        });
    };
    let root = path[..at].rsplit_once('/').map_or("", |(root, _)| root);
    let matcher = Glob::new(path)
        .map_err(|source| ScanError::Glob {
            glob: path.to_string(),
            source,
        })?
        .compile_matcher();
    Ok(Input {
        root: root.to_string(),
        matcher: Some(matcher),
    })
}

fn glob_set(globs: &[String]) -> Result<GlobSet, ScanError> {
    let mut builder = GlobSetBuilder::new();
    for glob in globs {
        builder.add(Glob::new(glob).map_err(|source| ScanError::Glob {
            glob: glob.clone(),
            source,
        })?);
    }
    builder.build().map_err(|source| ScanError::Glob {
        glob: globs.join(", "),
        source,
    })
}

/** every file under the asset paths of `assets`, sorted by path. a hidden
file or folder, such as `.DS_Store`, is skipped, and so is a file with an
extension rebar does not upload. */
pub fn scan(project: &Path, assets: &Assets) -> Result<Vec<File>, ScanError> {
    let exclude = glob_set(&assets.exclude)?;
    let rules: Vec<(GlobMatcher, &Rule)> = assets
        .rules
        .iter()
        .map(|rule| {
            Glob::new(&rule.glob)
                .map(|glob| (glob.compile_matcher(), rule))
                .map_err(|source| ScanError::Glob {
                    glob: rule.glob.clone(),
                    source,
                })
        })
        .collect::<Result<_, _>>()?;

    let mut files = Vec::new();
    for path in &assets.paths {
        let input = input(path)?;
        let root = project.join(&input.root);
        let walk = walkdir::WalkDir::new(&root)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
            });
        for entry in walk {
            let entry = entry.map_err(|error| ScanError::Io {
                path: root.display().to_string(),
                source: error.into(),
            })?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = slash(entry.path().strip_prefix(project).unwrap_or(entry.path()));
            if exclude.is_match(&relative)
                || input
                    .matcher
                    .as_ref()
                    .is_some_and(|m| !m.is_match(&relative))
            {
                continue;
            }
            let Some((mut kind, mime)) = entry
                .path()
                .extension()
                .and_then(|extension| classify(&extension.to_string_lossy()))
            else {
                continue;
            };
            let bytes = std::fs::read(entry.path()).map_err(|source| ScanError::Io {
                path: relative.clone(),
                source,
            })?;
            if mime == "model/x-rbxm" && crate::process::is_animation(&bytes) {
                kind = Kind::Animation;
            }
            let rule = rules
                .iter()
                .find(|(glob, _)| glob.is_match(&relative))
                .map(|(_, rule)| *rule);
            if let Some(name) = rule.and_then(|rule| rule.kind.as_deref()) {
                kind = match Kind::from_name(name) {
                    Some(forced @ (Kind::Model | Kind::Animation)) if mime == "model/x-rbxm" => {
                        forced
                    }
                    _ => {
                        return Err(ScanError::RuleKind {
                            glob: rule.map(|rule| rule.glob.clone()).unwrap_or_default(),
                            kind: name.to_string(),
                        });
                    }
                };
            }
            let key = slash(entry.path().strip_prefix(&root).unwrap_or(entry.path()));
            files.push(File {
                path: relative,
                key,
                kind,
                mime,
                hash: hash(&bytes),
                size: bytes.len() as u64,
                bleed: rule.and_then(|rule| rule.bleed).unwrap_or(assets.bleed),
                description: rule.and_then(|rule| rule.description.clone()),
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    Ok(files)
}

fn slash(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, file.as_bytes()).unwrap();
        }
        dir
    }

    #[test]
    fn walks_classifies_and_keys_from_the_input_folder() {
        let dir = project(&[
            "assets/icons/Sword.PNG",
            "assets/ui/click.ogg",
            "assets/notes.txt",
            "assets/.DS_Store",
            "assets/.hidden/x.png",
        ]);
        let files = scan(dir.path(), &Assets::default()).unwrap();
        let seen: Vec<(&str, &str, Kind)> = files
            .iter()
            .map(|file| (file.path.as_str(), file.key.as_str(), file.kind))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("assets/icons/Sword.PNG", "icons/Sword.PNG", Kind::Image),
                ("assets/ui/click.ogg", "ui/click.ogg", Kind::Audio),
            ]
        );
        assert_eq!(files[0].hash, hash(b"assets/icons/Sword.PNG"));
    }

    #[test]
    fn globs_excludes_and_rules_apply() {
        let dir = project(&["art/a.png", "art/b.jpg", "art/skip/c.png"]);
        let assets = Assets {
            paths: vec!["art/**/*.png".into()],
            exclude: vec!["art/skip/**".into()],
            rules: vec![Rule {
                glob: "art/a.png".into(),
                bleed: Some(false),
                description: Some("hero".into()),
                kind: None,
            }],
            ..Assets::default()
        };
        let files = scan(dir.path(), &assets).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].key, "a.png");
        assert!(!files[0].bleed);
        assert_eq!(files[0].description.as_deref(), Some("hero"));
    }
}
