//! DXBC containers (Direct3D 10/11 shader bytecode) and the mapping of compiled GPUI shaders
//! to the `.cso` names `gpui_renderer_d3d11`'s build script expects (ADR 0280).
//!
//! Written from the container's public description: a 32-byte header (`DXBC` magic, a 16-byte
//! checksum, a version `1`, the total size, the chunk count), a table of chunk offsets, then
//! chunks of `FourCC, u32 size, data`. We read four chunks:
//! - `SHDR`/`SHEX`: the first token holds the program type (bits 16–31: 0 pixel, 1 vertex) and
//!   the shader model (bits 4–7 major, 0–3 minor);
//! - `ISGN`/`OSGN`: `u32 count, u32 8`, then 24-byte elements (name offset, semantic index,
//!   system value, component type, register, mask, read/write mask);
//! - `RDEF`: `u32 cbuffer count, cbuffer offset, binding count, binding offset`, then the
//!   target version, flags and creator string offset; 32-byte bindings (name offset, input
//!   type, return type, dimension, samples, bind point, bind count, flags).

use std::collections::BTreeMap;

use crate::util::Res;

/// The renderer crate whose shaders the table below describes.
pub const RENDERER: &str = "gpui_renderer_d3d11";
/// Its version (the one in `Cargo.lock`).
pub const RENDERER_VERSION: &str = "0.3.0";
/// SHA-256 of its `src/shaders.hlsl`. The table is only valid for exactly this source.
pub const SHADERS_HLSL_SHA256: &str =
    "2ad091dc17a94084f160656f1bedd7fb76dbe0691e6a2908bd952cd94695b8e2";

/// A shader stage, as named in the `.cso` file suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// `vs_4_1`.
    Vertex,
    /// `ps_4_1`.
    Pixel,
}

impl Stage {
    fn suffix(self) -> &'static str {
        match self {
            Stage::Vertex => "vs",
            Stage::Pixel => "ps",
        }
    }
}

/// What one compiled shader must look like.
pub struct Spec {
    /// `SHADER_MODULES` entry of the build script.
    pub module: &'static str,
    /// Stage.
    pub stage: Stage,
    /// Names of the non-constant-buffer resources fxc kept in `RDEF`, sorted.
    pub resources: &'static [&'static str],
    /// The interpolated signature between the stages (`OSGN` of the vertex shader, `ISGN` of
    /// the pixel shader), in register order, as `<semantic><index>`.
    pub varying: &'static [&'static str],
    /// Pixel shaders: number of render targets written (`OSGN` length).
    pub targets: usize,
}

impl Spec {
    /// The file name `shader_object_name()` produces.
    pub fn file_name(&self) -> String {
        format!("{}_{}.cso", self.module, self.stage.suffix())
    }
}

const QUAD: &[&str] = &[
    "TEXCOORD0",
    "TEXCOORD2",
    "SV_Position0",
    "COLOR0",
    "COLOR1",
    "COLOR2",
];
const OPAQUE_QUAD: &[&str] = &["SV_Position0", "COLOR0"];
const SHADOW: &[&str] = &[
    "TEXCOORD0",
    "SV_Position0",
    "COLOR0",
    "TEXCOORD1",
    "TEXCOORD2",
    "TEXCOORD3",
    "TEXCOORD4",
];
const UNDERLINE: &[&str] = &["TEXCOORD0", "SV_Position0", "COLOR0"];
const PATH_TILE: &[&str] = &[
    "SV_Position0",
    "TEXCOORD0",
    "TEXCOORD2",
    "TEXCOORD1",
    "COLOR1",
    "COLOR2",
];
const MONO_SPRITE: &[&str] = &["SV_Position0", "POSITION0", "COLOR0", "SV_ClipDistance0"];
const POLY_SPRITE: &[&str] = &["TEXCOORD0", "TEXCOORD1", "SV_Position0", "POSITION0"];

/// The 16 shaders of `gpui_renderer_d3d11` 0.3.0, in `shader_bytes()` order. Each line comes
/// from `shaders.hlsl`: the `*FragmentInput` struct of the module (with `PreparedBackground`
/// or `PreparedBlurredRoundedRect` inlined where it is a field), the `StructuredBuffer`,
/// `Texture2D` and `SamplerState` the entry point reads, and the return type of the fragment
/// entry point (`SubpixelSpriteFragmentOutput` has two targets).
pub const SPECS: [Spec; 16] = [
    vs("quad", &["quads"], QUAD),
    ps("quad", &["quads"], QUAD, 1),
    vs("opaque_quad", &["quads"], OPAQUE_QUAD),
    ps("opaque_quad", &[], OPAQUE_QUAD, 1),
    vs("shadow", &["shadows"], SHADOW),
    ps("shadow", &["shadows"], SHADOW, 1),
    vs("underline", &["underlines"], UNDERLINE),
    ps("underline", &["underlines"], UNDERLINE, 1),
    vs("path_tile", &["path_paints", "path_tiles"], PATH_TILE),
    ps(
        "path_tile",
        &["path_curves", "path_paints", "path_tiles"],
        PATH_TILE,
        1,
    ),
    vs(
        "monochrome_sprite",
        &["mono_sprites", "t_sprite"],
        MONO_SPRITE,
    ),
    ps(
        "monochrome_sprite",
        &["s_sprite", "t_sprite"],
        MONO_SPRITE,
        1,
    ),
    vs(
        "subpixel_sprite",
        &["mono_sprites", "t_sprite"],
        MONO_SPRITE,
    ),
    ps("subpixel_sprite", &["s_sprite", "t_sprite"], MONO_SPRITE, 2),
    vs(
        "polychrome_sprite",
        &["poly_sprites", "t_sprite"],
        POLY_SPRITE,
    ),
    ps(
        "polychrome_sprite",
        &["poly_sprites", "s_sprite", "t_sprite"],
        POLY_SPRITE,
        1,
    ),
];

/// Shaders compiled from the same function, so fxc emits identical bytes and the linker keeps
/// one copy: `subpixel_sprite_vertex` is `return monochrome_sprite_vertex(vertex_id,
/// instance_id);`. Only these may share a blob.
pub const IDENTICAL: &[(&str, &str)] = &[("subpixel_sprite_vs.cso", "monochrome_sprite_vs.cso")];

const fn vs(
    module: &'static str,
    resources: &'static [&'static str],
    varying: &'static [&'static str],
) -> Spec {
    Spec {
        module,
        stage: Stage::Vertex,
        resources,
        varying,
        targets: 0,
    }
}

const fn ps(
    module: &'static str,
    resources: &'static [&'static str],
    varying: &'static [&'static str],
    targets: usize,
) -> Spec {
    Spec {
        module,
        stage: Stage::Pixel,
        resources,
        varying,
        targets,
    }
}

/// One element of an input or output signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigElem {
    /// Semantic name.
    pub name: String,
    /// Semantic index.
    pub index: u32,
    /// Register.
    pub register: u32,
    /// Component mask.
    pub mask: u8,
}

impl SigElem {
    fn label(&self) -> String {
        format!("{}{}", self.name, self.index)
    }
}

/// What we read from one DXBC container.
#[derive(Clone, Debug)]
pub struct Shader {
    /// Byte offset in the file it was found in.
    pub offset: usize,
    /// The whole container.
    pub bytes: Vec<u8>,
    /// Program type (`None` for anything but vertex or pixel).
    pub stage: Option<Stage>,
    /// Shader model `(major, minor)`.
    pub model: (u8, u8),
    /// `RDEF` bindings that are not constant buffers, sorted by name.
    pub resources: Vec<String>,
    /// `ISGN`.
    pub inputs: Vec<SigElem>,
    /// `OSGN`.
    pub outputs: Vec<SigElem>,
    /// `RDEF` creator string.
    pub creator: String,
    /// Chunk FourCCs in order.
    pub chunks: Vec<String>,
}

fn u32_at(b: &[u8], off: usize) -> Res<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| format!("truncated at {off}"))
}

fn cstr_at(b: &[u8], off: usize) -> Res<String> {
    let rest = b
        .get(off..)
        .ok_or_else(|| format!("string offset {off} out of range"))?;
    let end = rest
        .iter()
        .position(|&c| c == 0)
        .ok_or_else(|| format!("unterminated string at {off}"))?;
    String::from_utf8(rest[..end].to_vec()).map_err(|_| format!("non-UTF-8 string at {off}"))
}

fn signature(data: &[u8]) -> Res<Vec<SigElem>> {
    let count = u32_at(data, 0)? as usize;
    (0..count)
        .map(|i| {
            let e = 8 + 24 * i;
            Ok(SigElem {
                name: cstr_at(data, u32_at(data, e)? as usize)?,
                index: u32_at(data, e + 4)?,
                register: u32_at(data, e + 16)?,
                mask: *data.get(e + 20).ok_or("truncated signature")?,
            })
        })
        .collect()
}

/// Parses the container at the start of `b` (which may run past its end).
pub fn parse(b: &[u8], offset: usize) -> Res<Shader> {
    let err = |m: String| format!("DXBC at {offset:#x}: {m}");
    if b.get(..4) != Some(b"DXBC") {
        return Err(err("no DXBC magic".into()));
    }
    if u32_at(b, 20).map_err(&err)? != 1 {
        return Err(err("container version is not 1".into()));
    }
    let size = u32_at(b, 24).map_err(&err)? as usize;
    let count = u32_at(b, 28).map_err(&err)? as usize;
    if size < 32 + 4 * count || size > b.len() || count > 64 {
        return Err(err(format!("bad size {size} or chunk count {count}")));
    }
    let bytes = &b[..size];
    let mut chunks = Vec::new();
    let mut data: BTreeMap<String, &[u8]> = BTreeMap::new();
    for i in 0..count {
        let off = u32_at(bytes, 32 + 4 * i).map_err(&err)? as usize;
        let tag = bytes
            .get(off..off + 4)
            .ok_or_else(|| err(format!("chunk {i} offset {off} out of range")))?;
        let tag = String::from_utf8_lossy(tag).into_owned();
        let len = u32_at(bytes, off + 4).map_err(&err)? as usize;
        let body = bytes
            .get(off + 8..off + 8 + len)
            .ok_or_else(|| err(format!("chunk {tag} overruns the container")))?;
        chunks.push(tag.clone());
        if data.insert(tag.clone(), body).is_some() {
            return Err(err(format!("duplicate chunk {tag}")));
        }
    }
    let code = data
        .get("SHEX")
        .or_else(|| data.get("SHDR"))
        .ok_or_else(|| err("no SHDR/SHEX chunk".into()))?;
    let token = u32_at(code, 0).map_err(&err)?;
    let stage = match token >> 16 {
        0 => Some(Stage::Pixel),
        1 => Some(Stage::Vertex),
        _ => None,
    };
    let model = (((token >> 4) & 0xf) as u8, (token & 0xf) as u8);
    let rdef = data
        .get("RDEF")
        .ok_or_else(|| err("no RDEF chunk".into()))?;
    let bound = u32_at(rdef, 8).map_err(&err)? as usize;
    let bound_off = u32_at(rdef, 12).map_err(&err)? as usize;
    let mut resources = Vec::new();
    for i in 0..bound {
        let r = bound_off + 32 * i;
        // Input type 0 is a constant buffer: fxc keeps the declared `cbuffer`s, so they say
        // nothing about which entry point this is.
        if u32_at(rdef, r + 4).map_err(&err)? != 0 {
            resources.push(cstr_at(rdef, u32_at(rdef, r).map_err(&err)? as usize).map_err(&err)?);
        }
    }
    resources.sort();
    let creator = cstr_at(rdef, u32_at(rdef, 24).map_err(&err)? as usize).map_err(&err)?;
    let sig = |tag: &str| -> Res<Vec<SigElem>> {
        data.get(tag)
            .map_or(Ok(Vec::new()), |d| signature(d))
            .map_err(&err)
    };
    Ok(Shader {
        offset,
        bytes: bytes.to_vec(),
        stage,
        model,
        resources,
        inputs: sig("ISGN")?,
        outputs: sig("OSGN")?,
        creator,
        chunks,
    })
}

/// Every DXBC container embedded in `file` (an exe, or one `.cso`), in file order.
pub fn scan(file: &[u8]) -> Res<Vec<Shader>> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(pos) = find(&file[i..], b"DXBC") {
        let at = i + pos;
        match parse(&file[at..], at) {
            Ok(s) => {
                i = at + s.bytes.len();
                out.push(s);
            }
            // The four bytes occur by chance (in code or strings); a real container parses.
            Err(_) => i = at + 4,
        }
    }
    Ok(out)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn matches(s: &Shader, spec: &Spec) -> bool {
    let varying = match spec.stage {
        Stage::Vertex => &s.outputs,
        Stage::Pixel => &s.inputs,
    };
    let targets_ok = match spec.stage {
        Stage::Vertex => true,
        Stage::Pixel => s.outputs.len() == spec.targets,
    };
    s.stage == Some(spec.stage)
        && s.resources
            .iter()
            .map(String::as_str)
            .eq(spec.resources.iter().copied())
        && varying
            .iter()
            .map(SigElem::label)
            .eq(spec.varying.iter().map(|v| (*v).to_owned()))
        && targets_ok
}

/// The verified mapping: `.cso` name → bytes, plus what was checked.
pub struct Mapping {
    /// File name → container bytes, one per `SPECS` entry.
    pub files: BTreeMap<String, Vec<u8>>,
    /// One line per file: name, offset, size, stage, resources.
    pub report: Vec<String>,
    /// Whether the blobs appear in `shader_bytes()` order (identical ones once).
    pub in_source_order: bool,
}

/// Maps `shaders` (from one exe) to the 16 `.cso` names, or explains why it can't.
///
/// Rules, all enforced: every shader is a release (`/O3`, no `SDBG` debug chunk) shader
/// model 4.1 vertex or pixel shader from Microsoft's HLSL compiler; every spec matches
/// exactly one distinct blob; every blob matches at least one spec; a blob matching several
/// specs is allowed only for a pair in [`IDENTICAL`]; and each module's vertex output
/// signature equals its pixel input signature (registers and masks included).
pub fn map(shaders: &[Shader]) -> Res<Mapping> {
    let mut problems = Vec::new();
    for s in shaders {
        if s.model != (4, 1) || s.stage.is_none() {
            problems.push(format!(
                "blob at {:#x}: not a vs_4_1/ps_4_1 shader (model {:?}, stage {:?})",
                s.offset, s.model, s.stage
            ));
        }
        if s.chunks.iter().any(|c| c == "SDBG") {
            problems.push(format!(
                "blob at {:#x}: has debug info (SDBG): a debug build, not /O3",
                s.offset
            ));
        }
        if !s.creator.starts_with("Microsoft (R) HLSL Shader Compiler") {
            problems.push(format!(
                "blob at {:#x}: unexpected creator {:?}",
                s.offset, s.creator
            ));
        }
    }
    // Distinct blobs by content (an exe may keep identical copies apart).
    let mut distinct: Vec<&Shader> = Vec::new();
    for s in shaders {
        if !distinct.iter().any(|d| d.bytes == s.bytes) {
            distinct.push(s);
        }
    }
    let mut files = BTreeMap::new();
    let mut report = Vec::new();
    let mut names_of: Vec<Vec<String>> = vec![Vec::new(); distinct.len()];
    let mut order = Vec::new();
    for spec in &SPECS {
        let name = spec.file_name();
        let hits: Vec<usize> = (0..distinct.len())
            .filter(|&i| matches(distinct[i], spec))
            .collect();
        match hits.as_slice() {
            [i] => {
                let s = distinct[*i];
                names_of[*i].push(name.clone());
                if !order.contains(i) {
                    order.push(*i);
                }
                report.push(format!(
                    "{name:<26} <- blob at {:#09x}, {:>5} bytes, {:?}, resources [{}]",
                    s.offset,
                    s.bytes.len(),
                    spec.stage,
                    s.resources.join(", ")
                ));
                files.insert(name, s.bytes.clone());
            }
            [] => problems.push(format!("{name}: no blob matches")),
            many => problems.push(format!(
                "{name}: {} blobs match (at {})",
                many.len(),
                many.iter()
                    .map(|&i| format!("{:#x}", distinct[i].offset))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
    for (i, names) in names_of.iter().enumerate() {
        match names.as_slice() {
            [] => problems.push(format!(
                "blob at {:#x} matches no shader of {RENDERER} {RENDERER_VERSION}",
                distinct[i].offset
            )),
            [_] => {}
            [a, b]
                if IDENTICAL
                    .iter()
                    .any(|&(x, y)| (a == x && b == y) || (a == y && b == x)) => {}
            many => problems.push(format!(
                "blob at {:#x} matches several shaders: {}",
                distinct[i].offset,
                many.join(", ")
            )),
        }
    }
    // Each vertex shader must link to its pixel shader.
    for spec in SPECS.iter().filter(|s| s.stage == Stage::Vertex) {
        let vs_name = spec.file_name();
        let ps_name = format!("{}_ps.cso", spec.module);
        let (Some(v), Some(p)) = (files.get(&vs_name), files.get(&ps_name)) else {
            continue;
        };
        let (v, p) = (parse(v, 0)?, parse(p, 0)?);
        if v.outputs != p.inputs {
            problems.push(format!(
                "{vs_name} outputs do not match {ps_name} inputs (registers or masks differ)"
            ));
        }
    }
    if !problems.is_empty() {
        return Err(format!(
            "cannot map the shaders ({} DXBC blobs found):\n  {}",
            shaders.len(),
            problems.join("\n  ")
        ));
    }
    let in_source_order = order
        .windows(2)
        .all(|w| distinct[w[0]].offset < distinct[w[1]].offset);
    Ok(Mapping {
        files,
        report,
        in_source_order,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a container with `SHEX`, `RDEF`, `ISGN` and `OSGN` chunks (checksum zeroed).
    pub fn container(
        stage: Stage,
        resources: &[&str],
        inputs: &[(&str, u32, u32)],
        outputs: &[(&str, u32, u32)],
        salt: u8,
    ) -> Vec<u8> {
        fn sig(elems: &[(&str, u32, u32)]) -> Vec<u8> {
            let mut head = Vec::new();
            let mut names = Vec::new();
            let base = 8 + 24 * elems.len();
            head.extend((elems.len() as u32).to_le_bytes());
            head.extend(8u32.to_le_bytes());
            for (name, index, reg) in elems {
                let off = (base + names.len()) as u32;
                names.extend(name.as_bytes());
                names.push(0);
                for v in [off, *index, 0, 3, *reg] {
                    head.extend(v.to_le_bytes());
                }
                head.extend([0xf, 0, 0, 0]);
            }
            head.extend(names);
            head
        }
        let mut rdef = Vec::new();
        let header = 28;
        let bind_off = header;
        let all: Vec<(&str, u32)> = resources
            .iter()
            .map(|r| (*r, 5))
            .chain([("GlobalParams", 0)])
            .collect();
        let strings_off = bind_off + 32 * all.len();
        let mut strings = Vec::new();
        let mut binds = Vec::new();
        for (i, (name, ty)) in all.iter().enumerate() {
            let off = (strings_off + strings.len()) as u32;
            strings.extend(name.as_bytes());
            strings.push(0);
            for v in [off, *ty, 0, 0, 0, i as u32, 1, 0] {
                binds.extend(v.to_le_bytes());
            }
        }
        let creator_off = (strings_off + strings.len()) as u32;
        strings.extend(b"Microsoft (R) HLSL Shader Compiler 10.1\0");
        for v in [
            0u32,
            0,
            all.len() as u32,
            bind_off as u32,
            0x0041_0000,
            0,
            creator_off,
        ] {
            rdef.extend(v.to_le_bytes());
        }
        rdef.extend(binds);
        rdef.extend(strings);
        let ty: u32 = if stage == Stage::Vertex { 1 } else { 0 };
        let shex: Vec<u8> = [(ty << 16) | 0x41, 2, u32::from(salt)]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let chunks: [(&[u8; 4], Vec<u8>); 4] = [
            (b"RDEF", rdef),
            (b"ISGN", sig(inputs)),
            (b"OSGN", sig(outputs)),
            (b"SHEX", shex),
        ];
        let mut body = Vec::new();
        let mut offsets = Vec::new();
        let start = 32 + 4 * chunks.len();
        for (tag, data) in &chunks {
            offsets.push((start + body.len()) as u32);
            body.extend(*tag);
            body.extend((data.len() as u32).to_le_bytes());
            body.extend(data);
        }
        let total = (start + body.len()) as u32;
        let mut out = b"DXBC".to_vec();
        out.extend([0; 16]);
        out.extend(1u32.to_le_bytes());
        out.extend(total.to_le_bytes());
        out.extend((chunks.len() as u32).to_le_bytes());
        for o in offsets {
            out.extend(o.to_le_bytes());
        }
        out.extend(body);
        out
    }

    fn varying(labels: &[&str]) -> Vec<(&'static str, u32, u32)> {
        labels
            .iter()
            .enumerate()
            .map(|(reg, l)| {
                let split = l.trim_end_matches(|c: char| c.is_ascii_digit()).len();
                let name: &'static str = Box::leak(l[..split].to_owned().into_boxed_str());
                (name, l[split..].parse().unwrap(), reg as u32)
            })
            .collect()
    }

    /// A fake exe holding one blob per distinct spec (the identical vertex shader once).
    pub fn fake_exe() -> Vec<u8> {
        let mut exe = b"MZ padding DXBC not-a-container ".to_vec();
        for (i, spec) in SPECS.iter().enumerate() {
            if spec.file_name() == IDENTICAL[0].0 {
                continue;
            }
            let v = varying(spec.varying);
            let blob = match spec.stage {
                Stage::Vertex => container(
                    spec.stage,
                    spec.resources,
                    &[("SV_VertexID", 0, 0), ("SV_InstanceID", 0, 1)],
                    &v,
                    i as u8,
                ),
                Stage::Pixel => {
                    let t: Vec<_> = (0..spec.targets as u32)
                        .map(|r| ("SV_Target", r, r))
                        .collect();
                    container(spec.stage, spec.resources, &v, &t, i as u8)
                }
            };
            exe.extend(blob);
            exe.extend([0xcc; 7]);
        }
        exe
    }

    #[test]
    fn maps_all_sixteen_names_from_fifteen_blobs() {
        let shaders = scan(&fake_exe()).unwrap();
        assert_eq!(shaders.len(), 15);
        let m = map(&shaders).unwrap();
        assert_eq!(m.files.len(), 16);
        assert!(m.in_source_order);
        assert_eq!(
            m.files["subpixel_sprite_vs.cso"],
            m.files["monochrome_sprite_vs.cso"]
        );
        assert_ne!(
            m.files["subpixel_sprite_ps.cso"],
            m.files["monochrome_sprite_ps.cso"]
        );
        let parsed = parse(&m.files["path_tile_ps.cso"], 0).unwrap();
        assert_eq!(parsed.stage, Some(Stage::Pixel));
        assert_eq!(
            parsed.resources,
            ["path_curves", "path_paints", "path_tiles"]
        );
    }

    #[test]
    fn missing_ambiguous_and_unknown_blobs_are_errors() {
        let mut shaders = scan(&fake_exe()).unwrap();
        // Missing: drop opaque_quad_ps.
        let opaque = shaders.remove(3);
        let e = map(&shaders).err().unwrap();
        assert!(e.contains("opaque_quad_ps.cso: no blob matches"), "{e}");
        // Ambiguous: two different blobs that both look like opaque_quad_ps.
        let mut twin = opaque.clone();
        twin.bytes[40] ^= 1;
        twin.offset += 1;
        shaders.push(opaque);
        shaders.push(twin);
        let e = map(&shaders).err().unwrap();
        assert!(e.contains("opaque_quad_ps.cso: 2 blobs match"), "{e}");
        // Unknown: a pixel shader with an unexpected resource.
        let mut shaders = scan(&fake_exe()).unwrap();
        let stray = container(Stage::Pixel, &["mystery"], &[], &[("SV_Target", 0, 0)], 99);
        shaders.push(parse(&stray, 1 << 20).unwrap());
        let e = map(&shaders).err().unwrap();
        assert!(e.contains("matches no shader"), "{e}");
    }

    #[test]
    fn vertex_outputs_must_link_to_pixel_inputs() {
        let mut shaders = scan(&fake_exe()).unwrap();
        // quad_ps with the same semantics but every register moved by one.
        let shifted: Vec<_> = varying(QUAD)
            .into_iter()
            .map(|(n, i, r)| (n, i, r + 1))
            .collect();
        let bad = container(
            Stage::Pixel,
            &["quads"],
            &shifted,
            &[("SV_Target", 0, 0)],
            1,
        );
        shaders[1] = parse(&bad, shaders[1].offset).unwrap();
        let e = map(&shaders).err().unwrap();
        assert!(
            e.contains("quad_vs.cso outputs do not match quad_ps.cso inputs"),
            "{e}"
        );
    }

    #[test]
    fn rejects_debug_and_truncated_containers() {
        let mut shaders = scan(&fake_exe()).unwrap();
        shaders[0].chunks.push("SDBG".into());
        let e = map(&shaders).err().unwrap();
        assert!(e.contains("SDBG"), "{e}");
        let blob = container(Stage::Pixel, &[], &[], &[], 0);
        assert!(parse(&blob[..blob.len() - 1], 0).is_err());
        assert_eq!(scan(&blob[..blob.len() - 1]).unwrap().len(), 0);
    }

    #[test]
    fn spec_table_names_are_the_build_script_names() {
        let names: Vec<String> = SPECS.iter().map(Spec::file_name).collect();
        let modules = [
            "quad",
            "opaque_quad",
            "shadow",
            "path_tile",
            "underline",
            "monochrome_sprite",
            "subpixel_sprite",
            "polychrome_sprite",
        ];
        for m in modules {
            for s in ["vs", "ps"] {
                let n = format!("{m}_{s}.cso");
                assert_eq!(names.iter().filter(|x| **x == n).count(), 1, "{n}");
            }
        }
        assert_eq!(names.len(), 16);
    }
}
