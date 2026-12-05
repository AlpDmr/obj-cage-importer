# OBJ Cage Importer

A [SolidCraft](https://github.com/tangency-labs/solidcraft) plugin that opens the polygon cages in
an OBJ file as editable **Forms**, SolidCraft's subdivision surfaces. Model a SubD cage in the tool
you know, export it as OBJ, and keep shaping it in SolidCraft: each object in the file becomes one
Form, with its polygons as the control cage, fitted to a CAD body.

SolidCraft opens `.obj` files itself as mesh bodies. This plugin opens them as Forms instead, when
you choose it.

## Use it

1. Install it: in SolidCraft, open **Preferences › Plugins**, choose **Install plugin…** and pick
   `obj-cage-importer.zip` from the [releases](https://github.com/AlpDmr/obj-cage-importer/releases).
2. Choose **OBJ cages as Forms** in the Model tab's **Plugins** group, or in the Plugins menu, and
   pick the file.
3. Say what one unit in the file is and which axis is up, then **Open file**.

The file opens as a new design with one Form feature per object. Double-click a Form in the
browser's Features folder to edit its cage.

| Option | What it does |
|---|---|
| One unit in the file is | Millimetre (default), centimetre, metre, inch or foot. OBJ files carry no units: Maya usually exports centimetres, Blender metres. |
| Up axis in the file | Y up (default) stands the model up along SolidCraft's Z axis, as most modelling tools export. Z up keeps the coordinates as they are. |

From the command line or a script, pass `"format": "obj-cage-importer.open"` to `file.import` or
`doc.open`:

```sh
solidcraft-cli exec file.import '{"path": "cage.obj", "format": "obj-cage-importer.open", "options": {"units": "cm", "up": "y"}}'
```

## What it reads

- **Objects:** by `o`, or by `g` when the file has no `o`, as SolidCraft's own OBJ reader groups
  them. Faces before the first name belong to an object named after the file.
- **Faces:** `f` with any of `v`, `v/vt`, `v//vn` and `v/vt/vn`, and negative indices. Quads,
  triangles and other polygons of up to 32 corners. Forms subdivide all of them; quads give the
  cleanest surface.
- **Left out, and said so in the import report:** texture coordinates, normals, materials, lines,
  points and curves. A Form keeps the cage's shape only.

Faces that disagree with their neighbours about which way is out are turned to agree, and a
closed cage whose faces all face in is turned to face out; the import report counts them. Of an
open cage, the side most of its faces face is kept.

Each object's cage must be one SolidCraft can subdivide. An object that is not is left out, with
the reason in the import report, naming the OBJ vertex numbers and lines to fix:

- every edge belongs to one or two faces;
- the surface has two sides (a Möbius strip has one, so no turning makes its faces agree);
- around each vertex the faces form one fan (no bow-ties);
- at most 40,000 points and 30,000 faces, and every point within 100 m of the origin.

The plugin then opens the design privately and checks that SolidCraft can fit each Form as a CAD
body. A Form it can't fit, even at a raised tolerance, still opens with its cage, and the report
says why.

**Fit tolerance.** A Form's CAD body follows its subdivision surface within 0.05 mm, the app's
default for new Forms, or 0.02 % of the Form's largest side when that is more, up to 1 mm: no
fixed tolerance can be met by a large enough Form
([tangency-labs/solidcraft#24953](https://github.com/tangency-labs/solidcraft/issues/24953)).
When a Form still can't be fitted, SolidCraft 0.55.0 and later suggest a
tolerance that works, up to 1 mm; the plugin fits the Form again at it, rounded up, and the import
report says so. Each Form's tolerance is in the report's details.

**Creases.** OBJ has no standard way to store subdivision creases, so none are read. Add them in
SolidCraft with the Form editor's Crease tool.

## Build and test

You need Rust through [rustup](https://rustup.rs) (`rust-toolchain.toml` installs the toolchain and
the WebAssembly target), `wasm-tools` (`cargo install wasm-tools`) and SolidCraft 0.55.0 or later,
which comes with `solidcraft-cli`. The plugin runs on 0.52.0 and later, but the `sphere-cage` test
needs the tolerance 0.55.0 suggests.

```sh
cargo test                       # the OBJ reader and the cage checks
scripts/build.sh                 # Windows: powershell -ExecutionPolicy Bypass -File scripts\build.ps1
solidcraft-cli plugin check dist/obj-cage-importer
solidcraft-cli plugin test dist/obj-cage-importer --require-cases
```

The build makes `dist/obj-cage-importer/`, the package with its tests, and
`dist/obj-cage-importer.zip`, the file you install. `plugin test` opens each file in `tests/` and
checks the reply and the bodies against the case beside it.

| File | What it is |
|---|---|
| `src/obj.rs` | Reads the OBJ file's vertices, faces and objects. |
| `src/cage.rs` | Turns an object into a Form cage and checks it as SolidCraft does. |
| `src/lib.rs` | The importer: writes the design with a Form feature per object, checks it, and reports what was left out. |
| `wit/plugin.wit` | The interface between SolidCraft and plugins, from SolidCraft 0.55.0. |

## Releases

Raise `version` in `plugin.json`, commit, and push a tag of the same version, such as `v0.2.0`.
The workflow builds, checks and tests the plugin and publishes the release, and SolidCraft offers
it as an update to everyone who installed the plugin.

Made from the [SolidCraft plugin template](https://github.com/AlpDmr/solidcraft-plugin-template).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option. `wit/plugin.wit` comes from SolidCraft under the same terms.
