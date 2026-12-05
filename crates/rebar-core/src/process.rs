/*! what rebar does to a file before it sends it: an SVG becomes a PNG, and
an image gets its transparent pixels bled. the lockfile hashes the source
bytes, so a change here does not send every file again. */

use crate::codegen::Shape;
use rbx_dom_weak::WeakDom;
use rbx_dom_weak::types::Ref;
use std::collections::VecDeque;

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("could not render the SVG: {0}")]
    Svg(String),
    #[error("could not decode the image: {0}")]
    Image(#[from] image::ImageError),
}

/** the bytes and MIME type to upload for one file. `extension` is the
file's own. an image with no fully transparent pixel goes up as it is, since
bleed would change nothing but the encoding. */
pub fn prepare(
    bytes: Vec<u8>,
    extension: &str,
    mime: &'static str,
    bleed: bool,
) -> Result<(Vec<u8>, &'static str), ProcessError> {
    let (bytes, mime) = if extension.eq_ignore_ascii_case("svg") {
        (render_svg(&bytes)?, "image/png")
    } else {
        (bytes, mime)
    };
    if !bleed || !mime.starts_with("image/") {
        return Ok((bytes, mime));
    }
    let mut image = image::load_from_memory(&bytes)?.to_rgba8();
    if !bleed_alpha(&mut image) {
        return Ok((bytes, mime));
    }
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok((png, "image/png"))
}

/** an SVG as a PNG at its own size. `currentColor` renders white, as in
Asphalt and Tarmac, since an icon in a Roblox UI is tinted by its
ImageColor3. */
pub fn render_svg(bytes: &[u8]) -> Result<Vec<u8>, ProcessError> {
    use resvg::{tiny_skia, usvg};
    let mut options = usvg::Options {
        style_sheet: Some("svg { color: white; }".to_string()),
        ..usvg::Options::default()
    };
    options.fontdb_mut().load_system_fonts();
    let tree =
        usvg::Tree::from_data(bytes, &options).map_err(|e| ProcessError::Svg(e.to_string()))?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or_else(|| ProcessError::Svg("the SVG has no area".to_string()))?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap
        .encode_png()
        .map_err(|e| ProcessError::Svg(e.to_string()))
}

/** gives each fully transparent pixel the mean colour of its opaque or
already bled neighbours, outward from the opaque ones. alpha stays 0. a
scaled image samples those pixels at its edges, and black there shows as a
dark fringe. returns whether the image had a transparent pixel. */
pub fn bleed_alpha(image: &mut image::RgbaImage) -> bool {
    let (width, height) = image.dimensions();
    let index = |x: u32, y: u32| (y * width + x) as usize;
    let mut done: Vec<bool> = image.pixels().map(|pixel| pixel[3] != 0).collect();
    if done.iter().all(|&opaque| opaque) {
        return false;
    }
    if !done.iter().any(|&opaque| opaque) {
        return true;
    }

    let neighbours = |x: u32, y: u32| {
        (-1i64..=1)
            .flat_map(move |dy| (-1i64..=1).map(move |dx| (dx, dy)))
            .filter(|&offset| offset != (0, 0))
            .map(move |(dx, dy)| (x as i64 + dx, y as i64 + dy))
            .filter(move |&(nx, ny)| nx >= 0 && ny >= 0 && nx < width as i64 && ny < height as i64)
            .map(|(nx, ny)| (nx as u32, ny as u32))
    };

    let mut queue = VecDeque::new();
    for y in 0..height {
        for x in 0..width {
            if !done[index(x, y)] && neighbours(x, y).any(|(nx, ny)| done[index(nx, ny)]) {
                queue.push_back((x, y));
            }
        }
    }
    while let Some((x, y)) = queue.pop_front() {
        if done[index(x, y)] {
            continue;
        }
        let (mut sum, mut count) = ([0u32; 3], 0u32);
        for (nx, ny) in neighbours(x, y) {
            if done[index(nx, ny)] {
                let pixel = image.get_pixel(nx, ny);
                for channel in 0..3 {
                    sum[channel] += pixel[channel] as u32;
                }
                count += 1;
            } else {
                queue.push_back((nx, ny));
            }
        }
        let pixel = image.get_pixel_mut(x, y);
        for channel in 0..3 {
            pixel[channel] = (sum[channel] / count.max(1)) as u8;
        }
        done[index(x, y)] = true;
    }
    true
}

/** whether an `.rbxm` or `.rbxmx` holds an animation: its first instance is
a KeyframeSequence or a CurveAnimation. a file that does not parse counts as
a model, and the upload reports what is wrong with it. */
pub fn is_animation(bytes: &[u8]) -> bool {
    let Some(dom) = parse(bytes) else {
        return false;
    };
    dom.root()
        .children()
        .first()
        .and_then(|first| dom.get_by_ref(*first))
        .is_some_and(|instance| {
            matches!(
                instance.class.as_str(),
                "KeyframeSequence" | "CurveAnimation"
            )
        })
}

fn parse(bytes: &[u8]) -> Option<WeakDom> {
    if bytes.starts_with(b"<roblox!") {
        rbx_binary::from_reader(bytes).ok()
    } else {
        rbx_xml::from_reader_default(bytes).ok()
    }
}

/** the instance tree of an `.rbxm` or `.rbxmx` as `InsertService:LoadAsset`
gives it back: one top instance comes out as itself, several stay inside a
Model. `None` for a file that does not parse. */
pub fn shape(bytes: &[u8]) -> Option<Shape> {
    let dom = parse(bytes)?;
    let roots = dom.root().children();
    Some(match roots {
        [root] => node(&dom, *root),
        _ => Shape {
            class: "Model".to_string(),
            children: children(&dom, roots),
        },
    })
}

fn node(dom: &WeakDom, referent: Ref) -> Shape {
    let instance = dom.get_by_ref(referent).expect("a child is in its DOM");
    Shape {
        class: instance.class.to_string(),
        children: children(dom, instance.children()),
    }
}

/* a name two siblings share reaches the first one only, so the type keeps
that one. ponytail: a child named like a member of its parent, such as
"Size", gets a type that clashes with the member; a reflection lookup
would drop those. */
fn children(dom: &WeakDom, referents: &[Ref]) -> Vec<(String, Shape)> {
    let mut seen = std::collections::BTreeSet::new();
    referents
        .iter()
        .filter_map(|referent| dom.get_by_ref(*referent))
        .filter(|instance| seen.insert(instance.name.clone()))
        .map(|instance| (instance.name.clone(), node(dom, instance.referent())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bleed_fills_transparent_pixels_and_keeps_alpha() {
        // red opaque pixel at the left, two transparent black pixels to its right
        let mut image =
            image::RgbaImage::from_raw(3, 1, vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(bleed_alpha(&mut image));
        assert_eq!(image.get_pixel(1, 0).0, [255, 0, 0, 0]);
        assert_eq!(image.get_pixel(2, 0).0, [255, 0, 0, 0]);
    }

    #[test]
    fn an_opaque_image_is_sent_as_it_is() {
        let image = image::RgbaImage::from_raw(1, 1, vec![1, 2, 3, 255]).unwrap();
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (out, mime) = prepare(png.clone(), "png", "image/png", true).unwrap();
        assert_eq!(out, png);
        assert_eq!(mime, "image/png");
    }

    #[test]
    fn an_svg_renders_to_png() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="currentColor"/></svg>"#;
        let (png, mime) = prepare(svg.to_vec(), "svg", "image/png", false).unwrap();
        assert_eq!(mime, "image/png");
        let image = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (4, 2));
        assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }

    #[test]
    fn a_keyframe_sequence_is_an_animation() {
        let xml = br#"<roblox version="4"><Item class="KeyframeSequence" referent="R0"><Properties><string name="Name">Walk</string></Properties></Item></roblox>"#;
        assert!(is_animation(xml));
        let model = br#"<roblox version="4"><Item class="Model" referent="R0"><Properties><string name="Name">M</string></Properties></Item></roblox>"#;
        assert!(!is_animation(model));
        assert!(!is_animation(b"junk"));
    }

    #[test]
    fn shape_follows_the_children_and_unwraps_one_root() {
        let xml = br#"<roblox version="4"><Item class="Model" referent="R0"><Properties><string name="Name">Tree</string></Properties>
            <Item class="MeshPart" referent="R1"><Properties><string name="Name">Trunk</string></Properties>
                <Item class="PointLight" referent="R2"><Properties><string name="Name">Glow</string></Properties></Item>
            </Item>
            <Item class="Part" referent="R3"><Properties><string name="Name">Trunk</string></Properties></Item>
        </Item></roblox>"#;
        let shape = shape(xml).unwrap();
        assert_eq!(shape.class, "Model");
        // the second "Trunk" is unreachable by name, so only the first is typed
        assert_eq!(shape.children.len(), 1);
        let (name, trunk) = &shape.children[0];
        assert_eq!((name.as_str(), trunk.class.as_str()), ("Trunk", "MeshPart"));
        assert_eq!(trunk.children[0].1.class, "PointLight");
        assert!(super::shape(b"junk").is_none());
    }
}
