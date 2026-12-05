//! Opens the polygon cages of an OBJ file as editable SolidCraft Forms. Each object in the file
//! becomes one Form feature whose control cage is the object's polygons, so the subdivision
//! surface a modeller built in another tool can be edited and refined in SolidCraft.

mod cage;
mod obj;

wit_bindgen::generate!({ path: "wit", world: "importer-plugin" });

use craft::plugin::types::{FieldFailure, PluginError};
use craft::plugin::{design, evaluate, source};
use exports::craft::plugin::importer::Guest;
use serde_json::{Value, json};

/// The largest file read: a cage of the most points and faces a Form holds is far smaller.
const MAX_FILE_BYTES: u64 = 64 << 20;
/// The design file version the Form features are written in (SolidCraft 0.52.0).
const FORMAT: &str = "solidcraft/75";
/// How closely the fitted CAD surface follows the subdivision surface: the app's default for new
/// Forms, 0.05 mm, for a small Form, and a fixed share of a larger one's size, up to the 1 mm
/// SolidCraft allows. The 0.01 mm scripts default to can't be met by a 50 mm sphere, and no fixed
/// tolerance by a large enough Form (tangency-labs/solidcraft#24953).
const MIN_TOLERANCE_MM: f64 = 0.05;
const MAX_TOLERANCE_MM: f64 = 1.0;
const RELATIVE_TOLERANCE: f64 = 2e-4;

struct Importer;

impl Guest for Importer {
    fn import_file(
        _entry: String,
        file: source::FileInfo,
        options: String,
    ) -> Result<String, PluginError> {
        let options = Options::read(&options)?;
        if file.size > MAX_FILE_BYTES {
            return Err(PluginError::Unsupported(format!(
                "{} is {} MiB; a control cage file is much smaller, so this one is likely a dense mesh to open as a mesh body instead",
                file.name,
                file.size >> 20
            )));
        }
        let mut bytes = Vec::with_capacity(file.size as usize);
        while (bytes.len() as u64) < file.size {
            let chunk = source::read("", bytes.len() as u64, 1 << 20)?;
            if chunk.is_empty() {
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&bytes);
        let stem = file
            .name
            .rsplit_once('.')
            .map_or(file.name.as_str(), |(stem, _)| stem);
        let stem = if stem.is_empty() { "Cage" } else { stem };
        let (mut made, mut report) =
            convert(&text, &file.name, stem, &options).map_err(PluginError::Unsupported)?;
        check_fit(&mut made, &mut report);
        let made = made.to_string();
        for chunk in made.as_bytes().chunks(1 << 20) {
            design::write(chunk)?;
        }
        Ok(report.to_string())
    }
}

/// The importer's options, from its form in plugin.json.
struct Options {
    /// Millimetres per unit of the file.
    scale: f64,
    units: String,
    /// The file's up axis is Y, so it is turned to stand up along Z.
    y_up: bool,
}

impl Options {
    fn read(json: &str) -> Result<Self, PluginError> {
        let value: Value = serde_json::from_str(if json.trim().is_empty() { "{}" } else { json })
            .map_err(|e| invalid("options", e))?;
        let text = |key: &str, default: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or(default)
                .to_string()
        };
        let units = text("units", "mm");
        let scale = match units.as_str() {
            "mm" => 1.0,
            "cm" => 10.0,
            "m" => 1000.0,
            "in" => 25.4,
            "ft" => 304.8,
            other => {
                return Err(invalid(
                    "units",
                    format!("`{other}` is not one of mm, cm, m, in, ft"),
                ));
            }
        };
        let y_up = match text("up", "y").as_str() {
            "y" => true,
            "z" => false,
            other => return Err(invalid("up", format!("`{other}` is not y or z"))),
        };
        Ok(Self { scale, units, y_up })
    }

    /// A point of the file in SolidCraft's frame: millimetres, Z up.
    fn place(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        let s = self.scale;
        if self.y_up {
            [x * s, -z * s, y * s]
        } else {
            [x * s, y * s, z * s]
        }
    }
}

/// The phrase SolidCraft (0.55.0 and later) ends a failed fit with, before the tolerance in mm.
const SUGGESTION: &str = "Try a CAD fit tolerance of at least ";
/// How many times the design is checked: once, then again after each round of raised tolerances.
const CHECKS: usize = 3;

/// Opens the design in a private session and checks that SolidCraft can fit each Form as CAD.
/// A Form that fails with a suggested tolerance (SolidCraft 0.55.0 and later) is tried again at
/// it, rounded up; one that still can't be fitted stays in the design with its cage and is
/// reported. A design that can't be checked is reported as unchecked.
fn check_fit(design: &mut Value, report: &mut Value) {
    let mut raised: Vec<(u64, String, String)> = Vec::new();
    let mut failures = Vec::new();
    for round in 0..CHECKS {
        let timeline = match inspect(design) {
            Ok(timeline) => timeline,
            Err(why) => return unchecked(report, &why),
        };
        failures = timeline
            .iter()
            .filter_map(|f| {
                Some((
                    f["id"].as_u64()?,
                    f["name"].as_str().unwrap_or_default().to_string(),
                    f["error"].as_str()?.to_string(),
                ))
            })
            .collect::<Vec<_>>();
        if round + 1 == CHECKS {
            break;
        }
        let mut retried = false;
        for (id, _, error) in &failures {
            let Some(next) = suggested(error) else {
                continue;
            };
            let Some(feature) = design["features"]
                .as_array_mut()
                .and_then(|f| f.iter_mut().find(|f| f["id"] == *id))
            else {
                continue;
            };
            let current = feature["tolerance"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if current == next {
                continue;
            }
            feature["tolerance"] = json!(next);
            match raised.iter_mut().find(|r| r.0 == *id) {
                Some(entry) => entry.2 = next,
                None => raised.push((*id, current, next)),
            }
            retried = true;
        }
        if !retried {
            break;
        }
    }
    let failed: Vec<u64> = failures.iter().map(|f| f.0).collect();
    for (id, from, to) in &raised {
        if failed.contains(id) {
            continue;
        }
        let name = feature_name(design, *id);
        push(
            report,
            json!({"severity": "info", "title": "Fit tolerances raised", "subject": name,
            "message": format!("{name} could not be fitted within {from}, so it was fitted within {to}, the tolerance SolidCraft suggested."),
            "code": "tolerance-raised"}),
        );
        set_detail(report, &name, "tolerance", json!(to));
    }
    if !failures.is_empty() {
        let count = failures.len();
        let forms = if count == 1 {
            "1 Form".to_string()
        } else {
            format!("{count} Forms")
        };
        let summary = report["summary"].as_str().unwrap_or_default().to_string();
        report["summary"] = json!(format!("{summary}; {forms} could not be fitted as CAD"));
    }
    for (_, name, error) in failures {
        push(
            report,
            json!({"severity": "degraded", "title": "Forms that could not be fitted", "subject": name,
            "message": format!("SolidCraft could not turn {name} into a CAD body: {error}. The Form keeps its cage; edit it, or simplify the cage, to fit it."),
            "code": "not-fitted"}),
        );
        set_detail(report, &name, "status", json!("opened, not fitted"));
        set_detail(report, &name, "reason", json!(error));
    }
}

/// The design's timeline as SolidCraft evaluates it in a private session.
fn inspect(design: &Value) -> Result<Vec<Value>, String> {
    let made = design.to_string();
    let checked = (|| -> Result<Value, String> {
        for chunk in made.as_bytes().chunks(1 << 20) {
            evaluate::stage(chunk).map_err(|e| format!("{e:?}"))?;
        }
        let reply = evaluate::run("document.inspect", "{}").map_err(|e| format!("{e:?}"))?;
        serde_json::from_str(&reply).map_err(|e| e.to_string())
    })();
    evaluate::reset();
    let reply = checked?;
    match reply.get("error") {
        None => Ok(reply["timeline"].as_array().cloned().unwrap_or_default()),
        Some(error) => Err(error.as_str().unwrap_or("no reason given").to_string()),
    }
}

/// The tolerance a failed fit's error suggests, rounded up to two digits, when it has one that
/// SolidCraft allows.
fn suggested(error: &str) -> Option<String> {
    let (_, rest) = error.split_once(SUGGESTION)?;
    let number: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let value: f64 = number.parse().ok()?;
    (value.is_finite() && value > 0.0 && value <= MAX_TOLERANCE_MM).then(|| millimetres(value))
}

fn feature_name(design: &Value, id: u64) -> String {
    design["features"]
        .as_array()
        .and_then(|f| f.iter().find(|f| f["id"] == id))
        .and_then(|f| f["name"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn set_detail(report: &mut Value, name: &str, key: &str, value: Value) {
    if let Some(object) = report["details"]["objects"]
        .as_array_mut()
        .and_then(|o| o.iter_mut().find(|o| o["name"] == name))
    {
        object[key] = value;
    }
}

fn push(report: &mut Value, item: Value) {
    if let Some(items) = report["items"].as_array_mut() {
        items.push(item);
    }
}

fn unchecked(report: &mut Value, why: &str) {
    push(
        report,
        json!({"severity": "info", "title": "Forms not checked", "subject": "",
        "message": format!("The Forms could not be checked before opening ({why}); any that can't be fitted show an error on the timeline."),
        "code": "not-checked"}),
    );
}

/// The fit tolerance for a Form whose largest side is `size` mm, rounded up to two digits.
fn tolerance(size: f64) -> String {
    millimetres((size * RELATIVE_TOLERANCE).clamp(MIN_TOLERANCE_MM, MAX_TOLERANCE_MM))
}

/// `t` mm rounded up to two significant digits, at most the largest tolerance, as text.
fn millimetres(t: f64) -> String {
    let digits = (1 - t.log10().floor() as i32).max(0);
    let step = 10f64.powi(-digits);
    let t = ((t / step - 1e-9).ceil() * step).min(MAX_TOLERANCE_MM);
    let text = format!("{t:.*}", digits as usize);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    format!("{text} mm")
}

/// The longest prefix of `text` of at most `max` bytes that ends on a character boundary.
fn bounded(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim()
}

/// The design and the loss report for an OBJ file's text.
fn convert(
    text: &str,
    file_name: &str,
    stem: &str,
    options: &Options,
) -> Result<(Value, Value), String> {
    let parsed = obj::parse(text, bounded(stem, 256))?;
    let mut features = Vec::new();
    let mut bodies = Vec::new();
    let mut items = Vec::new();
    let mut details = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for object in &parsed.objects {
        let built = match &object.broken {
            Some(reason) => Err(reason.clone()),
            None => cage::build(&parsed.vertices, &object.faces, |p| options.place(p)),
        };
        let (cage, shape) = match built {
            Ok(built) => built,
            Err(reason) => {
                items.push(json!({"severity": "dropped", "title": "Objects not opened", "subject": object.name,
                    "message": format!("{} was left out: {reason}.", object.name), "code": "invalid-cage"}));
                details.push(json!({"name": object.name, "status": "left out", "faces": object.faces.len(), "reason": reason}));
                continue;
            }
        };
        let n = features.len() + 1;
        // Feature names need not be unique, but a timeline reads better when they are.
        let mut name = bounded(&object.name, 256).to_string();
        if name.is_empty() {
            name = format!("Form{n}");
        }
        let base = name.clone();
        let mut copy = 2;
        while !names.insert(name.clone()) {
            name = format!("{} {copy}", bounded(&base, 240));
            copy += 1;
        }
        let body = format!("Body{n}");
        let (definition, size) = definition(&cage, bounded(file_name, 4096), &name);
        let fit = tolerance(size);
        features.push(json!({
            "id": n, "name": name, "suppressed": false, "body_names": [body], "param_names": [format!("d{n}")],
            "type": "form", "definition": definition, "tolerance": fit, "operation": "new_body"
        }));
        bodies.push(body);
        details.push(json!({"name": name, "status": "opened", "points": cage.points.len(), "faces": cage.faces.len(),
            "tolerance": fit, "quads": shape.quads, "triangles": shape.triangles, "other_faces": shape.ngons, "open_edges": shape.open_edges,
            "turned_faces": shape.turned}));
        if shape.turned > 0 {
            let (faces, verb, whose) = if shape.turned == 1 {
                ("1 face".to_string(), "was", "its")
            } else {
                (format!("{} faces", shape.turned), "were", "their")
            };
            items.push(json!({"severity": "info", "title": "Faces turned to face out", "subject": name,
                "message": format!("{faces} of {name} {verb} turned to agree with {whose} neighbours and face out of the cage."),
                "code": "turned-faces"}));
        }
    }
    if features.is_empty() {
        let why = match items.first() {
            Some(item) => item["message"].as_str().unwrap_or_default().to_string(),
            None => "it has no faces".to_string(),
        };
        return Err(format!("{file_name} has no cage a Form can use: {why}"));
    }
    let attributes: Vec<&str> = [
        (parsed.texture_coordinates, "texture coordinates"),
        (parsed.normals, "normals"),
        (parsed.materials, "materials"),
    ]
    .into_iter()
    .filter_map(|(has, what)| has.then_some(what))
    .collect();
    if !attributes.is_empty() {
        items.push(json!({"severity": "info", "title": "Mesh attributes left out", "subject": file_name,
            "message": format!("A Form keeps the cage's shape only, so the file's {} were left out.", attributes.join(", ")),
            "code": "attributes"}));
    }
    if parsed.other_elements > 0 {
        items.push(json!({"severity": "dropped", "title": "Lines, points and curves left out", "subject": file_name,
            "message": format!("{} line, point or curve elements were left out: a Form is made of faces.", parsed.other_elements),
            "code": "not-faces"}));
    }
    if parsed.bad_line_count > 0 {
        let lines: Vec<String> = parsed.bad_lines.iter().map(usize::to_string).collect();
        items.push(json!({"severity": "dropped", "title": "Lines that could not be read", "subject": file_name,
            "message": format!("{} lines could not be read and were left out (line {}).", parsed.bad_line_count, lines.join(", ")),
            "code": "bad-line"}));
    }
    let opened = features.len();
    let left_out = parsed.objects.len() - opened;
    let summary = match (opened, left_out) {
        (1, 0) => "Opened 1 cage as a Form".to_string(),
        (n, 0) => format!("Opened {n} cages as Forms"),
        (n, m) => format!("Opened {n} of {} cages as Forms; {m} left out", n + m),
    };
    let design = json!({
        "format": FORMAT, "name": "", "units": "mm", "params": [], "features": features,
        "next_id": opened + 1, "reserved_body_names": bodies, "next_component_color_index": 0
    });
    let report = json!({"summary": summary, "items": items, "details": {
        "units": options.units, "up_axis": if options.y_up { "Y, turned to Z" } else { "Z" }, "objects": details}});
    Ok((design, report))
}

/// A Form's definition for a cage, as SolidCraft's own Blender import writes one: the cage
/// centred on its bounding box, placed back at that centre, and the box's size as the Form's
/// dimensions.
/// Also gives the largest side of the box.
fn definition(cage: &cage::Cage, file: &str, object: &str) -> (Value, f64) {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for p in &cage.points {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    let center: [f64; 3] = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
    let size: [f64; 3] = std::array::from_fn(|k| (max[k] - min[k]).clamp(0.1, 10_000.0));
    let points: Vec<[f64; 3]> = cage
        .points
        .iter()
        .map(|p| std::array::from_fn(|k| p[k] - center[k]))
        .collect();
    let mut definition = json!({
        "imported": {"file": file, "object": object},
        "cage": {"points": points, "faces": cage.faces},
        "parameters": {"kind": "box", "dimensions": size, "segments": [1, 1, 1], "radii": [20.0, 7.0], "path": []}
    });
    if center.iter().any(|c| *c != 0.0) {
        definition["placement"] =
            json!({"origin": center, "axes": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]});
    }
    (
        definition,
        (0..3).map(|k| max[k] - min[k]).fold(0.0, f64::max),
    )
}

fn invalid(field: &str, reason: impl ToString) -> PluginError {
    PluginError::InvalidInput(FieldFailure {
        field: field.into(),
        reason: reason.to_string(),
    })
}

export!(Importer);

#[cfg(test)]
mod tests {
    use super::*;

    const CUBE: &str = "o Box\nv -1 -1 -1\nv 1 -1 -1\nv 1 1 -1\nv -1 1 -1\nv -1 -1 1\nv 1 -1 1\nv 1 1 1\nv -1 1 1\n\
        f 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 4 1 5 8\n";

    #[test]
    fn writes_one_form_per_object_centred_on_its_box() {
        let options = Options::read(r#"{"units": "cm", "up": "y"}"#).unwrap();
        // The same box 5 units along X, as a second object.
        let shifted = "o Other\nv 4 -1 -1\nv 6 -1 -1\nv 6 1 -1\nv 4 1 -1\nv 4 -1 1\nv 6 -1 1\nv 6 1 1\nv 4 1 1\n\
            f -8 -5 -6 -7\nf -4 -3 -2 -1\nf -8 -7 -3 -4\nf -7 -6 -2 -3\nf -6 -5 -1 -2\nf -5 -8 -4 -1\n";
        let (design, report) =
            convert(&format!("{CUBE}{shifted}"), "two.obj", "two", &options).unwrap();
        let features = design["features"].as_array().unwrap();
        assert_eq!(features.len(), 2);
        assert_eq!(features[1]["name"], "Other");
        assert_eq!(features[1]["body_names"], json!(["Body2"]));
        assert_eq!(features[1]["param_names"], json!(["d2"]));
        assert_eq!(
            features[1]["definition"]["placement"]["origin"],
            json!([50.0, 0.0, 0.0])
        );
        assert_eq!(
            features[0]["definition"]["parameters"]["dimensions"],
            json!([20.0, 20.0, 20.0])
        );
        assert!(features[0]["definition"].get("placement").is_none());
        assert_eq!(design["next_id"], 3);
        assert_eq!(report["summary"], "Opened 2 cages as Forms");
    }

    #[test]
    fn scales_the_fit_tolerance_with_the_size() {
        assert_eq!(tolerance(20.0), "0.05 mm");
        assert_eq!(tolerance(777.0), "0.16 mm");
        assert_eq!(tolerance(2000.0), "0.4 mm");
        assert_eq!(tolerance(1e6), "1 mm");
    }

    #[test]
    fn reads_the_suggested_tolerance_rounded_up() {
        let error = |t: &str| {
            format!(
                "subdivision: sampled CAD fit deviation {t} mm exceeds 0.050000 mm. {SUGGESTION}{t} mm"
            )
        };
        assert_eq!(suggested(&error("0.070111")).as_deref(), Some("0.071 mm"));
        assert_eq!(suggested(&error("0.701107")).as_deref(), Some("0.71 mm"));
        assert_eq!(suggested(&error("0.070000")).as_deref(), Some("0.07 mm"));
        assert_eq!(suggested(&error("1.000000")).as_deref(), Some("1 mm"));
        assert_eq!(
            suggested("mesh budget exceeded; best sampled deviation 1.780810 mm"),
            None
        );
    }

    #[test]
    fn turns_y_up_to_z_up() {
        let options = Options::read(r#"{"up": "y"}"#).unwrap();
        assert_eq!(options.place([1.0, 2.0, 3.0]), [1.0, -3.0, 2.0]);
        let options = Options::read(r#"{"up": "z", "units": "in"}"#).unwrap();
        assert_eq!(
            options.place([1.0, 2.0, 3.0]),
            [25.4, 50.8, 76.19999999999999]
        );
    }

    #[test]
    fn reports_objects_left_out_and_fails_when_none_is_left() {
        let options = Options::read("{}").unwrap();
        let broken = "o Bad\nv 0 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 3\nf 1 2 3\n";
        let (design, report) = convert(
            &format!("{CUBE}{}", broken.replace("f 1 2 3", "f 9 10 11")),
            "x.obj",
            "x",
            &options,
        )
        .unwrap();
        assert_eq!(design["features"].as_array().unwrap().len(), 1);
        assert_eq!(
            report["summary"],
            "Opened 1 of 2 cages as Forms; 1 left out"
        );
        assert_eq!(report["items"][0]["severity"], "dropped");
        let e = convert(broken, "bad.obj", "bad", &options).err().unwrap();
        assert!(e.contains("same vertices"), "{e}");
        let e = convert("v 0 0 0\n", "empty.obj", "empty", &options)
            .err()
            .unwrap();
        assert!(e.contains("no faces"), "{e}");
    }
}
