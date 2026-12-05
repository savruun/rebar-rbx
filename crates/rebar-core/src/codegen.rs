/*! the generated modules: Luau in strict mode, and a `.d.ts` for
roblox-ts. both nest to mirror the folders, so `assets/icons/sword.png` reads
as `assets.images.icons.sword`. */

use std::collections::BTreeMap;
use std::fmt::Write;

/// the value of one leaf.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// an asset, written as `"rbxassetid://<id>"`.
    Asset(u64),
    /// a pass or product, written as the bare number.
    Id(u64),
    /// a path the Studio target serves, written as given, e.g. `"rbxasset://rebar/icons/sword.png"`.
    Uri(String),
    /// a model, written as a function that returns a copy of it. `fidelity` names an `Enum.RenderFidelity` item.
    Model {
        id: u64,
        fidelity: Option<&'static str>,
        /// the instance tree, for the return type. `None` types the copy as `Instance`.
        shape: Option<Shape>,
    },
}

/// an instance and its children by name, read from a model file.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub class: String,
    pub children: Vec<(String, Shape)>,
}

/** writes `shape` as `Class & { Child: ... }`, in Luau or, with `ts`, in
TypeScript. both read the same intersection, so the two outputs match. */
fn write_shape(out: &mut String, shape: &Shape, depth: usize, ts: bool) {
    out.push_str(&shape.class);
    if shape.children.is_empty() {
        return;
    }
    out.push_str(" & {\n");
    let indent = "\t".repeat(depth + 1);
    for (name, child) in &shape.children {
        out.push_str(&indent);
        match (ts, bare(name)) {
            (false, true) => out.push_str(name),
            (false, false) => {
                let _ = write!(out, "[{}]", quote(name));
            }
            (true, true) => {
                let _ = write!(out, "readonly {name}");
            }
            (true, false) => {
                let _ = write!(out, "readonly {}", quote(name));
            }
        }
        out.push_str(": ");
        write_shape(out, child, depth + 1, ts);
        out.push_str(if ts { ";\n" } else { ",\n" });
    }
    out.push_str(&"\t".repeat(depth));
    out.push('}');
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Leaf { value: Value, source: String },
    Branch(Tree),
}

/// one table of the module. keys are sorted, so a run writes the same bytes as the last one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tree(pub BTreeMap<String, Node>);

/// two sources that give one key in one table.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{first} and {second} both generate the key `{key}`; rename one of them")]
pub struct Collision {
    pub key: String,
    pub first: String,
    pub second: String,
}

const KEYWORDS: &[&str] = &[
    "and", "break", "continue", "do", "else", "elseif", "end", "export", "false", "for",
    "function", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true",
    "type", "typeof", "until", "while",
];

/** a path segment as a Luau identifier. a character that no identifier
holds becomes `_`, a leading digit gets a `_` in front, and a keyword gets
a `_` after it. two segments can map to one key; [`Tree::insert`] reports
that as a [`Collision`]. */
pub fn sanitize(segment: &str) -> String {
    let mut key: String = segment
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if key.is_empty() || key.starts_with(|c: char| c.is_ascii_digit()) {
        key.insert(0, '_');
    }
    if KEYWORDS.contains(&key.as_str()) {
        key.push('_');
    }
    key
}

impl Tree {
    /** adds `value` at `path`. a segment is a key as it is: the nested
    style passes each through [`sanitize`], and the flat style passes the
    whole path as one. `source` names the file or config entry in a
    collision message. */
    pub fn insert(&mut self, path: &[&str], value: Value, source: &str) -> Result<(), Collision> {
        let (last, parents) = path.split_last().expect("a path has a segment");
        let mut tree = self;
        for segment in parents {
            let key = segment.to_string();
            let node = tree
                .0
                .entry(key.clone())
                .or_insert_with(|| Node::Branch(Tree::default()));
            tree = match node {
                Node::Branch(tree) => tree,
                Node::Leaf { source: first, .. } => {
                    return Err(Collision {
                        key,
                        first: first.clone(),
                        second: source.to_string(),
                    });
                }
            };
        }
        let key = last.to_string();
        if let Some(node) = tree.0.get(&key) {
            let first = match node {
                Node::Leaf { source, .. } => source.clone(),
                Node::Branch(branch) => branch.first_source(),
            };
            return Err(Collision {
                key,
                first,
                second: source.to_string(),
            });
        }
        tree.0.insert(
            key,
            Node::Leaf {
                value,
                source: source.to_string(),
            },
        );
        Ok(())
    }

    fn has_model(&self) -> bool {
        self.0.values().any(|node| match node {
            Node::Leaf { value, .. } => matches!(value, Value::Model { .. }),
            Node::Branch(tree) => tree.has_model(),
        })
    }

    fn first_source(&self) -> String {
        match self.0.values().next() {
            Some(Node::Leaf { source, .. }) => source.clone(),
            Some(Node::Branch(tree)) => tree.first_source(),
            None => String::new(),
        }
    }
}

/// whether a key can be written bare, as `sword` in place of `["sword"]`.
fn bare(key: &str) -> bool {
    sanitize(key) == key
}

/// a string literal that Luau and TypeScript both read back as `text`.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/** loads a model once and keeps it as a template. the asset wraps its
instances in one Model, so a single instance comes out of that wrapper.
RenderFidelity can be set at run time, MeshId cannot, so the mesh stays as
uploaded. */
const MODEL_LOADER: &str = r#"local InsertService = game:GetService("InsertService")

local function model(id: number, fidelity: Enum.RenderFidelity?): () -> Instance
	local template: Instance? = nil
	return function(): Instance
		if not template then
			local wrapper = InsertService:LoadAsset(id)
			local children = wrapper:GetChildren()
			local root = if #children == 1 then children[1] else wrapper
			root.Parent = nil
			if fidelity then
				local parts = root:GetDescendants()
				table.insert(parts, root)
				for _, part in parts do
					if part:IsA("MeshPart") then
						(part :: MeshPart).RenderFidelity = fidelity
					end
				end
			end
			template = root
		end
		return (template :: Instance):Clone()
	end
end

"#;

/** the Luau module. it returns the tree, after the model loader when a
leaf is a model. with `content`, each asset is a `Content` value in place
of a string. */
pub fn luau(tree: &Tree, content: bool) -> String {
    let mut out = String::from("--!strict\n-- generated by rebar, do not edit\n");
    if tree.has_model() {
        out.push_str(MODEL_LOADER);
    }
    out.push_str("return ");
    write_luau(&mut out, tree, 0, content);
    out.push('\n');
    out
}

fn write_luau(out: &mut String, tree: &Tree, depth: usize, content: bool) {
    if tree.0.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{\n");
    let indent = "\t".repeat(depth + 1);
    for (key, node) in &tree.0 {
        if bare(key) {
            let _ = write!(out, "{indent}{key} = ");
        } else {
            let _ = write!(out, "{indent}[{}] = ", quote(key));
        }
        match node {
            Node::Leaf { value, .. } => write_value(out, value, depth + 1, content),
            Node::Branch(branch) => write_luau(out, branch, depth + 1, content),
        }
        out.push_str(",\n");
    }
    out.push_str(&"\t".repeat(depth));
    out.push('}');
}

fn write_value(out: &mut String, value: &Value, depth: usize, content: bool) {
    let uri = match value {
        Value::Id(id) => {
            let _ = write!(out, "{id}");
            return;
        }
        Value::Asset(id) => quote(&format!("rbxassetid://{id}")),
        Value::Uri(uri) => quote(uri),
        Value::Model {
            id,
            fidelity,
            shape,
        } => {
            match fidelity {
                Some(name) => write!(out, "model({id}, Enum.RenderFidelity.{name})"),
                None => write!(out, "model({id})"),
            }
            .ok();
            if let Some(shape) = shape {
                out.push_str(" :: () -> (");
                write_shape(out, shape, depth, false);
                out.push(')');
            }
            return;
        }
    };
    if content {
        let _ = write!(out, "Content.fromUri({uri})");
    } else {
        out.push_str(&uri);
    }
}

/** the roblox-ts declaration of the same module. every key is readonly, so
a script cannot write an ID over another by mistake. */
pub fn dts(tree: &Tree, content: bool) -> String {
    let mut out = String::from("// generated by rebar, do not edit\ndeclare const assets: ");
    write_dts(&mut out, tree, 0, content);
    out.push_str(";\nexport = assets;\n");
    out
}

fn write_dts(out: &mut String, tree: &Tree, depth: usize, content: bool) {
    if tree.0.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{\n");
    let indent = "\t".repeat(depth + 1);
    for (key, node) in &tree.0 {
        if bare(key) {
            let _ = write!(out, "{indent}readonly {key}: ");
        } else {
            let _ = write!(out, "{indent}readonly {}: ", quote(key));
        }
        match node {
            Node::Leaf {
                value: Value::Model { shape, .. },
                ..
            } => {
                out.push_str("() => ");
                match shape {
                    Some(shape) => write_shape(out, shape, depth + 1, true),
                    None => out.push_str("Instance"),
                }
            }
            Node::Leaf { value, .. } => out.push_str(match value {
                Value::Id(_) => "number",
                Value::Asset(_) | Value::Uri(_) if content => "Content",
                Value::Asset(_) | Value::Uri(_) | Value::Model { .. } => "string",
            }),
            Node::Branch(branch) => write_dts(out, branch, depth + 1, content),
        }
        out.push_str(";\n");
    }
    out.push_str(&"\t".repeat(depth));
    out.push('}');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Tree {
        let mut tree = Tree::default();
        tree.insert(
            &["images", "icons", "sword"],
            Value::Asset(123),
            "icons/sword.png",
        )
        .unwrap();
        tree.insert(
            &["sounds", "ui", "click"],
            Value::Asset(789),
            "ui/click.ogg",
        )
        .unwrap();
        tree.insert(&["passes", "vip"], Value::Id(111), "passes.vip")
            .unwrap();
        tree
    }

    #[test]
    fn luau_nests_by_folder_and_sorts_keys() {
        assert_eq!(
            luau(&sample(), false),
            "--!strict\n-- generated by rebar, do not edit\nreturn {\n\
             \timages = {\n\t\ticons = {\n\t\t\tsword = \"rbxassetid://123\",\n\t\t},\n\t},\n\
             \tpasses = {\n\t\tvip = 111,\n\t},\n\
             \tsounds = {\n\t\tui = {\n\t\t\tclick = \"rbxassetid://789\",\n\t\t},\n\t},\n}\n"
        );
    }

    #[test]
    fn dts_types_ids_as_numbers_and_assets_as_strings() {
        let out = dts(&sample(), false);
        assert!(out.contains("readonly vip: number;"));
        assert!(out.contains("readonly sword: string;"));
        assert!(out.ends_with("export = assets;\n"));
    }

    #[test]
    fn flat_keys_are_quoted_and_content_wraps_assets() {
        let mut tree = Tree::default();
        tree.insert(&["images", "icons/sword.png"], Value::Asset(1), "a")
            .unwrap();
        tree.insert(&["images", "say \"hi\""], Value::Asset(2), "b")
            .unwrap();
        let out = luau(&tree, true);
        assert!(
            out.contains("[\"icons/sword.png\"] = Content.fromUri(\"rbxassetid://1\"),"),
            "{out}"
        );
        assert!(out.contains("[\"say \\\"hi\\\"\"] = "), "{out}");
        let out = dts(&tree, true);
        assert!(
            out.contains("readonly \"icons/sword.png\": Content;"),
            "{out}"
        );
    }

    #[test]
    fn a_model_is_a_loader_call() {
        let mut tree = Tree::default();
        tree.insert(
            &["models", "tree"],
            Value::Model {
                id: 5,
                fidelity: Some("Precise"),
                shape: Some(Shape {
                    class: "Model".into(),
                    children: vec![(
                        "Trunk".into(),
                        Shape {
                            class: "MeshPart".into(),
                            children: vec![(
                                "leaf glow".into(),
                                Shape {
                                    class: "PointLight".into(),
                                    children: vec![],
                                },
                            )],
                        },
                    )],
                }),
            },
            "tree.rbxm",
        )
        .unwrap();
        tree.insert(
            &["models", "rock"],
            Value::Model {
                id: 6,
                fidelity: None,
                shape: None,
            },
            "rock.fbx",
        )
        .unwrap();
        let out = luau(&tree, true);
        assert!(out.contains("local function model("), "{out}");
        assert!(
            out.contains(
                "tree = model(5, Enum.RenderFidelity.Precise) :: () -> (Model & {\n\
                 \t\t\tTrunk: MeshPart & {\n\
                 \t\t\t\t[\"leaf glow\"]: PointLight,\n\
                 \t\t\t},\n\
                 \t\t}),"
            ),
            "{out}"
        );
        assert!(out.contains("rock = model(6),"), "{out}");
        let out = dts(&tree, false);
        assert!(out.contains("readonly rock: () => Instance;"), "{out}");
        assert!(
            out.contains(
                "readonly Trunk: MeshPart & {\n\t\t\t\treadonly \"leaf glow\": PointLight;"
            ),
            "{out}"
        );
        // no model, no loader
        assert!(!luau(&sample(), false).contains("InsertService"));
    }

    #[test]
    fn sanitize_makes_identifiers() {
        assert_eq!(sanitize("sword"), "sword");
        assert_eq!(sanitize("big-sword v2"), "big_sword_v2");
        assert_eq!(sanitize("2x"), "_2x");
        assert_eq!(sanitize("end"), "end_");
        assert_eq!(sanitize(""), "_");
    }

    #[test]
    fn two_files_with_one_key_collide() {
        let mut tree = Tree::default();
        tree.insert(
            &["images", &sanitize("big-sword")],
            Value::Asset(1),
            "big-sword.png",
        )
        .unwrap();
        let err = tree
            .insert(
                &["images", &sanitize("big_sword")],
                Value::Asset(2),
                "big_sword.png",
            )
            .unwrap_err();
        assert_eq!(err.first, "big-sword.png");
        assert_eq!(err.second, "big_sword.png");
    }

    #[test]
    fn a_file_and_a_folder_with_one_key_collide() {
        let mut tree = Tree::default();
        tree.insert(&["images", "icons"], Value::Asset(1), "icons.png")
            .unwrap();
        let err = tree
            .insert(
                &["images", "icons", "sword"],
                Value::Asset(2),
                "icons/sword.png",
            )
            .unwrap_err();
        assert_eq!(err.key, "icons");
        assert_eq!(err.first, "icons.png");

        let mut tree = Tree::default();
        tree.insert(
            &["images", "icons", "sword"],
            Value::Asset(2),
            "icons/sword.png",
        )
        .unwrap();
        let err = tree
            .insert(&["images", "icons"], Value::Asset(1), "icons.png")
            .unwrap_err();
        assert_eq!(err.first, "icons/sword.png");
    }
}
