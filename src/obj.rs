//! Reads the polygons of a Wavefront OBJ file: vertices (`v`) and faces (`f`, with any of `v`,
//! `v/vt`, `v//vn` and `v/vt/vn`, and negative indices counting back), grouped into objects by
//! `o`, or by `g` when the file has no `o`. Everything else is noted and left out. The file is
//! untrusted, so counts are capped and every face is checked.

use std::collections::BTreeMap;

/// Most vertices and faces read from one file, and most objects.
pub const MAX_VERTICES: usize = 2_000_000;
pub const MAX_FACES: usize = 2_000_000;
pub const MAX_OBJECTS: usize = 256;

/// A face: its corners as indices into [`Parsed::vertices`], and the line it is on.
pub struct Face {
    pub corners: Vec<usize>,
    pub line: usize,
}

/// The faces of one object, in file order.
pub struct Object {
    pub name: String,
    pub faces: Vec<Face>,
    /// Why the object can't be opened, when one of its faces is broken.
    pub broken: Option<String>,
}

#[derive(Default)]
pub struct Parsed {
    pub vertices: Vec<[f64; 3]>,
    pub objects: Vec<Object>,
    /// What the file has that a Form does not keep.
    pub texture_coordinates: bool,
    pub normals: bool,
    pub materials: bool,
    /// Line and point elements (`l`, `p`), and curves and surfaces (`curv`, `surf`, ...).
    pub other_elements: usize,
    /// Lines that could not be read, with their numbers (the first few).
    pub bad_lines: Vec<usize>,
    pub bad_line_count: usize,
}

/// One face corner's vertex index: 1-based, or negative counting back from the last vertex read.
fn vertex_index(token: &str, len: usize) -> Option<usize> {
    let value: i64 = token.split('/').next()?.parse().ok()?;
    let len = i64::try_from(len).ok()?;
    let index = if value < 0 {
        len.checked_add(value)?
    } else {
        value.checked_sub(1)?
    };
    (0..len).contains(&index).then_some(index as usize)
}

pub fn parse(text: &str, default_name: &str) -> Result<Parsed, String> {
    let mut out = Parsed::default();
    // Faces with the `o` and `g` names in force when they were read.
    let mut faces: Vec<(usize, usize, Face, Option<String>)> = Vec::new();
    let mut names: Vec<String> = vec![default_name.to_string()];
    let mut by_name: BTreeMap<String, usize> = BTreeMap::from([(default_name.to_string(), 0)]);
    let (mut object, mut group) = (0usize, 0usize);
    let mut has_o = false;
    let mut name_slot = |name: &str, names: &mut Vec<String>| -> usize {
        let name = if name.is_empty() { default_name } else { name };
        *by_name.entry(name.to_string()).or_insert_with(|| {
            names.push(name.to_string());
            names.len() - 1
        })
    };
    let bad = |out: &mut Parsed, line: usize| {
        out.bad_line_count += 1;
        if out.bad_lines.len() < 5 {
            out.bad_lines.push(line);
        }
    };

    // A line ending in `\` continues on the next one.
    let mut pending = String::new();
    let mut pending_start = 0usize;
    for (i, raw) in text.lines().enumerate() {
        let number = i + 1;
        let content = raw.split('#').next().unwrap_or("");
        if pending.is_empty() {
            pending_start = number;
        }
        if let Some(stripped) = content.trim_end().strip_suffix('\\') {
            pending.push_str(stripped);
            pending.push(' ');
            continue;
        }
        pending.push_str(content);
        let line = std::mem::take(&mut pending);
        let number = pending_start;
        let mut tokens = line.split_whitespace();
        let Some(keyword) = tokens.next() else {
            continue;
        };
        match keyword {
            "v" => {
                if out.vertices.len() >= MAX_VERTICES {
                    return Err(format!("the file has more than {MAX_VERTICES} vertices"));
                }
                let c: Vec<f64> = tokens.take(3).filter_map(|t| t.parse().ok()).collect();
                match c[..] {
                    [x, y, z] => out.vertices.push([x, y, z]),
                    _ => {
                        // Keep the numbering: faces count vertices by position.
                        out.vertices.push([f64::NAN; 3]);
                        bad(&mut out, number);
                    }
                }
            }
            "vt" => out.texture_coordinates = true,
            "vn" => out.normals = true,
            "usemtl" | "mtllib" => out.materials = true,
            "o" => {
                has_o = true;
                object = name_slot(line.trim()[1..].trim(), &mut names);
            }
            "g" => group = name_slot(line.trim()[1..].trim(), &mut names),
            "f" | "fo" => {
                if faces.len() >= MAX_FACES {
                    return Err(format!("the file has more than {MAX_FACES} faces"));
                }
                let tokens: Vec<&str> = tokens.collect();
                let corners: Option<Vec<usize>> = tokens
                    .iter()
                    .map(|t| vertex_index(t, out.vertices.len()))
                    .collect();
                let (corners, broken) = match corners {
                    Some(c) if c.len() >= 3 => (c, None),
                    Some(c) => (
                        c,
                        Some(format!(
                            "the face on line {number} has fewer than 3 corners"
                        )),
                    ),
                    None => (
                        Vec::new(),
                        Some(format!(
                            "the face on line {number} names a vertex the file does not have"
                        )),
                    ),
                };
                faces.push((
                    object,
                    group,
                    Face {
                        corners,
                        line: number,
                    },
                    broken,
                ));
            }
            "l" | "p" | "curv" | "curv2" | "surf" => out.other_elements += 1,
            // Smoothing groups, attributes and other statements a cage does not need.
            "s" | "vp" | "cstype" | "deg" | "bmat" | "step" | "parm" | "trim" | "hole" | "scrv"
            | "sp" | "end" | "con" | "mg" | "bevel" | "c_interp" | "d_interp" | "lod"
            | "maplib" | "usemap" | "shadow_obj" | "trace_obj" | "ctech" | "stech" => {}
            _ => bad(&mut out, number),
        }
    }

    // Objects come from `o` when the file has it, else from `g`, as SolidCraft's own OBJ reader
    // groups them.
    let mut objects: BTreeMap<usize, Object> = BTreeMap::new();
    let mut order: Vec<usize> = Vec::new();
    for (o, g, face, broken) in faces {
        let slot = if has_o { o } else { g };
        let entry = objects.entry(slot).or_insert_with(|| {
            order.push(slot);
            Object {
                name: names[slot].clone(),
                faces: Vec::new(),
                broken: None,
            }
        });
        if entry.broken.is_none() {
            entry.broken = broken;
        }
        entry.faces.push(face);
    }
    if order.len() > MAX_OBJECTS {
        return Err(format!(
            "the file has {} objects; this importer opens at most {MAX_OBJECTS}",
            order.len()
        ));
    }
    out.objects = order
        .into_iter()
        .filter_map(|slot| objects.remove(&slot))
        .collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_corner_forms_negative_indices_and_continuations() {
        let text = "v 0 0 0\nv 1 0 0\nv 1 1 0 \\\n\nv 0 1 0\nf 1/1 2/2/2 -2//3 \\\n -1\n";
        let parsed = parse(text, "file").unwrap();
        assert_eq!(parsed.vertices.len(), 4);
        assert_eq!(parsed.objects.len(), 1);
        assert_eq!(parsed.objects[0].faces[0].corners, vec![0, 1, 2, 3]);
        assert!(parsed.objects[0].broken.is_none());
    }

    #[test]
    fn groups_by_o_when_present_else_by_g() {
        let base = "v 0 0 0\nv 1 0 0\nv 1 1 0\n";
        let by_g = parse(
            &format!("{base}g A\nf 1 2 3\ng B\nf 1 2 3\ng A\nf 3 2 1\n"),
            "file",
        )
        .unwrap();
        assert_eq!(
            by_g.objects
                .iter()
                .map(|o| (o.name.as_str(), o.faces.len()))
                .collect::<Vec<_>>(),
            [("A", 2), ("B", 1)]
        );
        let by_o = parse(&format!("{base}o X\ng A\nf 1 2 3\ng B\nf 1 2 3\n"), "file").unwrap();
        assert_eq!(by_o.objects.len(), 1);
        assert_eq!(by_o.objects[0].name, "X");
        let unnamed = parse(&format!("{base}f 1 2 3\n"), "cube").unwrap();
        assert_eq!(unnamed.objects[0].name, "cube");
    }

    #[test]
    fn marks_broken_faces() {
        let parsed = parse("v 0 0 0\nv 1 0 0\nf 1 2 7\n", "file").unwrap();
        assert!(
            parsed.objects[0]
                .broken
                .as_deref()
                .unwrap()
                .contains("line 3")
        );
        let parsed = parse("v 0 0 0\nv 1 0 0\nf 1 2\n", "file").unwrap();
        assert!(
            parsed.objects[0]
                .broken
                .as_deref()
                .unwrap()
                .contains("fewer than 3")
        );
    }
}
