//! Turns an object's faces into a Form control cage and checks it the way SolidCraft does before
//! it subdivides one, so a cage it would refuse is reported here, in terms of the OBJ file.

use crate::obj::Face;
use std::collections::{BTreeMap, BTreeSet};

/// The most points and faces an editable Form holds, and how far from the origin a point may be.
pub const MAX_POINTS: usize = 40_000;
pub const MAX_FACES: usize = 30_000;
pub const MAX_COORDINATE_MM: f64 = 100_000.0;
const MAX_FACE_CORNERS: usize = 32;
const MAX_VALENCE: usize = 64;

pub struct Cage {
    /// In millimetres, Z up.
    pub points: Vec<[f64; 3]>,
    pub faces: Vec<Vec<usize>>,
}

/// What the faces of a cage are like, for the report.
#[derive(Default)]
pub struct Shape {
    pub quads: usize,
    pub triangles: usize,
    pub ngons: usize,
    pub open_edges: usize,
    /// Faces whose corner order was reversed to agree with their neighbours or to face out.
    pub turned: usize,
}

/// The cage of `faces`: only the vertices they use, renumbered in order of use and moved by
/// `place`. Every message names vertices by their number in the file (1-based) and faces by
/// their line.
pub fn build(
    vertices: &[[f64; 3]],
    faces: &[Face],
    place: impl Fn([f64; 3]) -> [f64; 3],
) -> Result<(Cage, Shape), String> {
    if faces.len() > MAX_FACES {
        return Err(format!(
            "it has {} faces; a Form holds at most {MAX_FACES}",
            faces.len()
        ));
    }
    let mut renumber: BTreeMap<usize, usize> = BTreeMap::new();
    let mut original: Vec<usize> = Vec::new();
    let mut cage = Cage {
        points: Vec::new(),
        faces: Vec::with_capacity(faces.len()),
    };
    for face in faces {
        let mut corners = Vec::with_capacity(face.corners.len());
        for &v in &face.corners {
            let next = renumber.len();
            let index = *renumber.entry(v).or_insert_with(|| {
                original.push(v);
                next
            });
            corners.push(index);
        }
        cage.faces.push(corners);
    }
    if original.len() > MAX_POINTS {
        return Err(format!(
            "it has {} points; a Form holds at most {MAX_POINTS}",
            original.len()
        ));
    }
    for &v in &original {
        let p = vertices[v];
        if p.iter().any(|c| !c.is_finite()) {
            return Err(format!("vertex {} is not three numbers", v + 1));
        }
        let q = place(p);
        let far = q.iter().fold(0.0f64, |m, c| m.max(c.abs()));
        if far > MAX_COORDINATE_MM {
            return Err(format!(
                "vertex {} is {far:.0} mm from the origin and a Form stays within {MAX_COORDINATE_MM:.0} mm: choose smaller units",
                v + 1
            ));
        }
        cage.points.push(q);
    }
    let turned = orient(&mut cage, faces)?;
    let mut shape = check(&cage, faces, &original)?;
    shape.turned = turned;
    Ok((cage, shape))
}

/// Turns faces so that each one agrees with its neighbours across every shared edge, and each
/// closed piece faces out. Of an open piece, the way most of its faces already face is kept.
/// Returns how many faces were turned. An edge of more than two faces is left for [`check`] to
/// report; a one-sided surface, which no turning fixes, is refused here.
fn orient(cage: &mut Cage, faces: &[Face]) -> Result<usize, String> {
    let mut edges: BTreeMap<(usize, usize), Vec<(usize, bool)>> = BTreeMap::new();
    for (fi, face) in cage.faces.iter().enumerate() {
        for k in 0..face.len() {
            let (a, b) = (face[k], face[(k + 1) % face.len()]);
            if a != b {
                edges
                    .entry((a.min(b), a.max(b)))
                    .or_default()
                    .push((fi, a < b));
            }
        }
    }
    let mut neighbours: Vec<Vec<(usize, bool)>> = vec![Vec::new(); cage.faces.len()];
    let mut open = vec![false; cage.faces.len()];
    for uses in edges.values() {
        match uses[..] {
            // Two faces agree when they run along their edge in opposite directions; `same`
            // says they run the same way, so one of them must turn.
            [(f, a), (g, b)] if f != g => {
                neighbours[f].push((g, a == b));
                neighbours[g].push((f, a == b));
            }
            [(f, _)] => open[f] = true,
            _ => {}
        }
    }
    let mut flip: Vec<Option<bool>> = vec![None; cage.faces.len()];
    let mut turned = 0;
    for seed in 0..cage.faces.len() {
        if flip[seed].is_some() {
            continue;
        }
        flip[seed] = Some(false);
        let mut piece = vec![seed];
        let mut pending = vec![seed];
        while let Some(f) = pending.pop() {
            let mine = flip[f].unwrap_or(false);
            for &(g, same) in &neighbours[f] {
                let wanted = mine ^ same;
                match flip[g] {
                    None => {
                        flip[g] = Some(wanted);
                        piece.push(g);
                        pending.push(g);
                    }
                    Some(have) if have != wanted => {
                        return Err(format!(
                            "its faces can't all face one way: it is one-sided, like a Möbius strip, around the faces on lines {} and {}",
                            faces[f].line, faces[g].line
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        let flipped = piece.iter().filter(|&&f| flip[f] == Some(true)).count();
        let mut invert = 2 * flipped > piece.len();
        if !piece.iter().any(|&f| open[f]) {
            // A closed piece faces out when its signed volume, with the turns made, is positive.
            let mut volume = 0.0;
            for &f in &piece {
                let face = &cage.faces[f];
                let p = |i: usize| cage.points[face[i]];
                let mut part = 0.0;
                for k in 1..face.len() - 1 {
                    let (a, b, c) = (p(0), p(k), p(k + 1));
                    part += a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                        + a[2] * (b[0] * c[1] - b[1] * c[0]);
                }
                volume += if flip[f] == Some(true) { -part } else { part };
            }
            invert = volume < 0.0;
        }
        for &f in &piece {
            if (flip[f] == Some(true)) != invert {
                cage.faces[f].reverse();
                turned += 1;
            }
        }
    }
    Ok(turned)
}

struct Edge {
    faces: Vec<usize>,
    /// Whether the first face runs along it from the lower to the higher point.
    forward: bool,
}

fn check(cage: &Cage, faces: &[Face], original: &[usize]) -> Result<Shape, String> {
    let vertex = |i: usize| original[i] + 1;
    let mut shape = Shape::default();
    let mut edges: BTreeMap<(usize, usize), Edge> = BTreeMap::new();
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); cage.points.len()];
    let mut seen: BTreeMap<Vec<usize>, usize> = BTreeMap::new();
    for (fi, face) in cage.faces.iter().enumerate() {
        let line = faces[fi].line;
        if face.len() > MAX_FACE_CORNERS {
            return Err(format!(
                "the face on line {line} has {} corners; a Form face has at most {MAX_FACE_CORNERS}",
                face.len()
            ));
        }
        match face.len() {
            3 => shape.triangles += 1,
            4 => shape.quads += 1,
            _ => shape.ngons += 1,
        }
        let mut sorted = face.clone();
        sorted.sort_unstable();
        if sorted.windows(2).any(|w| w[0] == w[1]) {
            return Err(format!("the face on line {line} uses one vertex twice"));
        }
        if let Some(&other) = seen.get(&sorted) {
            return Err(format!(
                "the faces on lines {} and {line} have the same vertices",
                faces[other].line
            ));
        }
        seen.insert(sorted, fi);
        for &v in face {
            incident[v].push(fi);
            if incident[v].len() > MAX_VALENCE {
                return Err(format!(
                    "vertex {} is a corner of more than {MAX_VALENCE} faces",
                    vertex(v)
                ));
            }
        }
        for k in 0..face.len() {
            let (a, b) = (face[k], face[(k + 1) % face.len()]);
            let key = (a.min(b), a.max(b));
            match edges.get_mut(&key) {
                Some(edge) => {
                    let first = faces[edge.faces[0]].line;
                    if edge.faces.len() != 1 {
                        return Err(format!(
                            "the edge between vertices {} and {} belongs to more than two faces (lines {first} and {line} among them)",
                            vertex(key.0),
                            vertex(key.1)
                        ));
                    }
                    if edge.forward == (a < b) {
                        return Err(format!(
                            "the faces on lines {first} and {line} face opposite ways across the edge between vertices {} and {}: \
                             flip one of them so the cage's normals agree",
                            vertex(key.0),
                            vertex(key.1)
                        ));
                    }
                    edge.faces.push(fi);
                }
                None => {
                    edges.insert(
                        key,
                        Edge {
                            faces: vec![fi],
                            forward: a < b,
                        },
                    );
                }
            }
        }
    }
    // Around every vertex its faces must form one fan, closed or with an open edge on each side.
    let mut around: Vec<Vec<(usize, usize)>> = vec![Vec::new(); cage.points.len()];
    for (&(a, b), edge) in &edges {
        around[a].push((a, b));
        around[b].push((a, b));
        if edge.faces.len() == 1 {
            shape.open_edges += 1;
        }
    }
    for (v, faces_here) in incident.iter().enumerate() {
        let open = around[v]
            .iter()
            .filter(|key| edges[key].faces.len() == 1)
            .count();
        if !matches!(open, 0 | 2) {
            return Err(format!(
                "vertex {} is where {open} open edges meet: split it so each piece is a separate fan",
                vertex(v)
            ));
        }
        let mut reached = BTreeSet::new();
        let mut pending = vec![faces_here[0]];
        while let Some(f) = pending.pop() {
            if !reached.insert(f) {
                continue;
            }
            for key in &around[v] {
                let edge = &edges[key];
                if edge.faces.contains(&f) {
                    pending.extend(edge.faces.iter().copied().filter(|n| !reached.contains(n)));
                }
            }
        }
        if reached.len() != faces_here.len() {
            return Err(format!(
                "vertex {} joins faces that share no edge around it: split it so each piece is a separate fan",
                vertex(v)
            ));
        }
    }
    Ok(shape)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faces(list: &[&[usize]]) -> Vec<Face> {
        list.iter()
            .enumerate()
            .map(|(i, c)| Face {
                corners: c.to_vec(),
                line: i + 10,
            })
            .collect()
    }
    const CUBE: [[f64; 3]; 8] = [
        [0., 0., 0.],
        [1., 0., 0.],
        [1., 1., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        [1., 0., 1.],
        [1., 1., 1.],
        [0., 1., 1.],
    ];
    const CUBE_FACES: [&[usize]; 6] = [
        &[0, 3, 2, 1],
        &[4, 5, 6, 7],
        &[0, 1, 5, 4],
        &[1, 2, 6, 5],
        &[2, 3, 7, 6],
        &[3, 0, 4, 7],
    ];

    #[test]
    fn accepts_a_closed_cube_and_an_open_square() {
        let (cage, shape) = build(&CUBE, &faces(&CUBE_FACES), |p| p).unwrap();
        assert_eq!(
            (
                cage.points.len(),
                cage.faces.len(),
                shape.quads,
                shape.open_edges
            ),
            (8, 6, 6, 0)
        );
        let (cage, shape) = build(&CUBE, &faces(&[&[4, 5, 6, 7]]), |p| p).unwrap();
        assert_eq!(
            (cage.points.len(), cage.faces, shape.open_edges),
            (4, vec![vec![0, 1, 2, 3]], 4)
        );
    }

    /// Six times the signed volume a closed cage encloses.
    fn volume(cage: &Cage) -> f64 {
        let mut sum = 0.0;
        for face in &cage.faces {
            let p = |i: usize| cage.points[face[i]];
            for k in 1..face.len() - 1 {
                let (a, b, c) = (p(0), p(k), p(k + 1));
                sum += a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]);
            }
        }
        sum
    }

    /// The Z part of a flat face's normal, from its first three corners.
    fn normal_z(cage: &Cage, f: usize) -> f64 {
        let [a, b, c] = [0, 1, 2].map(|i| cage.points[cage.faces[f][i]]);
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }

    #[test]
    fn turns_a_flipped_face_and_refuses_nonmanifold_edges() {
        let mut flipped = CUBE_FACES;
        flipped[1] = &[7, 6, 5, 4];
        let (cage, shape) = build(&CUBE, &faces(&flipped), |p| p).unwrap();
        assert_eq!(shape.turned, 1);
        assert!(volume(&cage) > 0.0);
        let fin: Vec<&[usize]> = vec![&[0, 1, 5, 4], &[1, 0, 3, 2], &[0, 1, 6, 7]];
        let e = build(&CUBE, &faces(&fin), |p| p).err().unwrap();
        assert!(
            e.contains("more than two faces") && e.contains("vertices 1 and 2"),
            "{e}"
        );
    }

    #[test]
    fn turns_an_inside_out_cube_and_keeps_an_open_sheet_as_most_of_it_faces() {
        let inside_out: Vec<Vec<usize>> = CUBE_FACES
            .iter()
            .map(|f| f.iter().rev().copied().collect())
            .collect();
        let inside_out: Vec<&[usize]> = inside_out.iter().map(Vec::as_slice).collect();
        let (cage, shape) = build(&CUBE, &faces(&inside_out), |p| p).unwrap();
        assert_eq!(shape.turned, 6);
        assert!(volume(&cage) > 0.0);
        // Three squares in a row facing down, then one facing up: the one turns.
        let pts: Vec<[f64; 3]> = (0..10)
            .map(|i| [(i % 5) as f64, (i / 5) as f64, 0.0])
            .collect();
        let strip: Vec<&[usize]> = vec![&[0, 5, 6, 1], &[1, 6, 7, 2], &[2, 7, 8, 3], &[3, 4, 9, 8]];
        let (cage, shape) = build(&pts, &faces(&strip), |p| p).unwrap();
        assert_eq!(shape.turned, 1);
        assert!((0..4).all(|f| normal_z(&cage, f) < 0.0));
    }

    #[test]
    fn refuses_a_one_sided_strip() {
        // A band of four squares whose ends meet with a half twist.
        let pts: Vec<[f64; 3]> = (0..8)
            .map(|i| [(i % 4) as f64, (i / 4) as f64, ((i % 4) as f64).sin()])
            .collect();
        let band: Vec<&[usize]> = vec![&[0, 1, 5, 4], &[1, 2, 6, 5], &[2, 3, 7, 6], &[3, 4, 0, 7]];
        let e = build(&pts, &faces(&band), |p| p).err().unwrap();
        assert!(e.contains("one-sided"), "{e}");
    }

    #[test]
    fn refuses_bow_ties_and_far_points() {
        // Two squares sharing only vertex 3 (index 2).
        let pts = [
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [2., 1., 0.],
            [2., 2., 0.],
            [1., 2., 0.],
        ];
        let e = build(&pts, &faces(&[&[0, 1, 2, 3], &[2, 4, 5, 6]]), |p| p)
            .err()
            .unwrap();
        assert!(e.contains("vertex 3"), "{e}");
        let e = build(&CUBE, &faces(&CUBE_FACES), |p| {
            [p[0] * 200_000., p[1], p[2]]
        })
        .err()
        .unwrap();
        assert!(e.contains("smaller units"), "{e}");
    }
}
